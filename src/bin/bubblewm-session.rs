//! Root-only supervisor for one BubbleWM Wayland login session.
//!
//! The supervisor never reads the password. It inherits the greeter's private
//! stdin pipe into the dedicated worker and independently verifies the
//! worker's post-PAM session metadata against logind.

use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read},
    os::fd::{FromRawFd, OwnedFd},
    os::unix::process::CommandExt,
    process::{self, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use bubblewm::{
    logind::resolve_session_for_pid,
    session_control::{SessionWorker, validate_password_pipe_fd},
    session_guardian::{SessionGuardian, VtRecoveryLock, run_guardian},
};

const WORKER: &str = "/usr/libexec/bubblewm-session-worker";
const SUPERVISOR: &str = "/usr/bin/bubblewm-session";
const STARTUP_TIMEOUT: Duration = Duration::from_secs(5);
const METADATA_TIMEOUT: Duration = Duration::from_secs(10);
const SCOPE_STOP_TIMEOUT: Duration = Duration::from_secs(15);

fn main() {
    match run() {
        Ok(code) => process::exit(code),
        Err(error) => {
            eprintln!("bubblewm-session: {error}");
            process::exit(1);
        }
    }
}

fn run() -> Result<i32, String> {
    let arguments: Vec<OsString> = std::env::args_os().collect();
    let mode = arguments.get(1).and_then(|argument| argument.to_str());
    if mode == Some("--clean-sockets") && arguments.len() == 3 {
        let session_id = arguments[2]
            .to_str()
            .ok_or("identifiant de session invalide")?;
        return bubblewm::session_sockets::cleanup_for_current_user(session_id)
            .map(|()| 0)
            .map_err(|error| error.to_string());
    }
    if unsafe { libc::geteuid() } != 0 {
        return Err("ce helper doit être lancé par le superviseur système".into());
    }

    match mode {
        Some("serve") if arguments.len() >= 4 => serve(&arguments[2], &arguments[3..]),
        Some("run") if arguments.len() == 4 => login(&arguments[2], &arguments[3]),
        Some("--guardian") if arguments.len() == 3 => {
            let vt = arguments[2]
                .to_str()
                .and_then(|value| value.parse().ok())
                .filter(|vt| (1..=63).contains(vt))
                .ok_or("terminal invalide")?;
            run_guardian(vt)
                .map(|()| 0)
                .map_err(|error| error.to_string())
        }
        _ => Err(
            "usage: bubblewm-session run UTILISATEUR /dev/ttyN | serve /dev/ttyN UTILISATEUR…"
                .into(),
        ),
    }
}

fn login(user: &OsStr, tty: &OsStr) -> Result<i32, String> {
    let user = user
        .to_str()
        .ok_or_else(|| "identifiant utilisateur invalide".to_owned())?;
    let tty = tty.to_str().ok_or_else(|| "terminal invalide".to_owned())?;
    let vt = validate_vt(tty)?;

    validate_password_pipe_fd(libc::STDIN_FILENO).map_err(|error| {
        format!(
            "le mot de passe doit être transmis sur un pipe stdin, jamais saisi dans le helper: {error}"
        )
    })?;
    let recovery = acquire_recovery_lock(vt)?;

    // posix_spawn preserves fd 0 while mapping only the private control
    // socket to fd 3. The worker consumes the secret directly from stdin.
    let mut worker = SessionWorker::start(
        OsStr::new(WORKER),
        &[OsString::from(user), OsString::from(tty)],
        STARTUP_TIMEOUT,
    )
    .map_err(|error| format!("impossible de démarrer le worker PAM: {error}"))?;

    // Keep the privileged orchestration in a separately tested state machine.
    // The worker's PID and metadata are independently checked against logind.
    bubblewm::session_lifecycle::supervise_session(
        &mut worker,
        METADATA_TIMEOUT,
        SCOPE_STOP_TIMEOUT,
        resolve_session_for_pid,
        |pid, session| {
            let guardian = SessionGuardian::start(pid, session, &recovery)?;
            Ok(move |completion| guardian.complete(completion))
        },
        bubblewm::logind::stop_session_scope,
    )
}

fn acquire_recovery_lock(vt: u32) -> Result<VtRecoveryLock, String> {
    VtRecoveryLock::acquire(vt)
        .map_err(|error| format!("nettoyage de la session précédente sur tty{vt}: {error}"))
}

/// Starts each greeter on the already activated, dedicated VT. Only this
/// supervisor can choose the VT, the eligible accounts and the child programs.
fn serve(tty: &OsStr, users: &[OsString]) -> Result<i32, String> {
    let tty_name = tty.to_str().ok_or("terminal invalide")?;
    let vt = validate_vt(tty_name)?;
    let active = std::fs::read_to_string("/sys/class/tty/tty0/active")
        .map_err(|error| format!("impossible de vérifier le VT actif: {error}"))?;
    if tty_name.strip_prefix("/dev/") != Some(active.trim()) {
        return Err("le superviseur doit démarrer sur son VT dédié et actif".into());
    }
    let names = users
        .iter()
        .map(|user| {
            user.to_str()
                .map(str::to_owned)
                .ok_or("identifiant invalide")
        })
        .collect::<Result<Vec<_>, _>>()?;
    let allowed = bubblewm::greeter::accounts(&names).map_err(|error| error.to_string())?;
    bubble_greeter::GreeterModel::new(allowed)
        .map_err(|error| format!("liste de comptes invalide: {error:?}"))?;

    let mut status = "ready";
    loop {
        drop(acquire_recovery_lock(vt)?);
        let (password, writer) = password_pipe().map_err(|error| error.to_string())?;
        let mut child = Command::new(WORKER)
            .arg("--greeter")
            .arg(tty)
            .arg(status)
            .args(users)
            .env_clear()
            .stdin(Stdio::from(writer))
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| format!("impossible de démarrer BubbleGreeter: {error}"))?;
        let mut selection = Vec::new();
        let output = child.stdout.take().ok_or("canal du greeter absent")?;
        let read = output
            .take((bubble_greeter::MAX_USERNAME_BYTES + 1) as u64)
            .read_to_end(&mut selection);
        // EOF comes after the greeter exits. Wait for the helper as well so
        // PAM closes and the keyboard and DRM files are released before login.
        let exited = child.wait().map_err(|error| error.to_string())?;
        read.map_err(|error| error.to_string())?;
        if !exited.success() {
            return Err(format!("BubbleGreeter s'est arrêté: {exited}"));
        }
        if selection.is_empty() {
            return Ok(0);
        }
        let user = names
            .iter()
            .find(|user| user.as_bytes() == selection)
            .ok_or("compte non autorisé par BubbleSession")?;

        let started = Instant::now();
        let result = Command::new(SUPERVISOR)
            .arg("run")
            .arg(user)
            .arg(tty)
            // Keep the PAM worker out of the foreground process group so a
            // hangup on the service's controlling VT cannot interrupt cleanup.
            .process_group(0)
            .env_clear()
            .stdin(Stdio::from(password))
            .status()
            .map_err(|error| format!("impossible de démarrer BubbleSession: {error}"))?;
        status = if result.success() { "ended" } else { "failed" };
        if !result.success() {
            // Rate limit failed attempts without retaining a password.
            thread::sleep(Duration::from_secs(2).saturating_sub(started.elapsed()));
        }
    }
}

fn password_pipe() -> io::Result<(File, File)> {
    let mut fds = [-1; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: pipe2 returned two fresh descriptors owned by this process.
    let [reader, writer] = fds.map(|fd| File::from(unsafe { OwnedFd::from_raw_fd(fd) }));
    Ok((reader, writer))
}

fn validate_vt(tty: &str) -> Result<u32, String> {
    let Some(number) = tty.strip_prefix("/dev/tty") else {
        return Err("terminal invalide: un VT /dev/ttyN est requis".into());
    };
    number
        .parse::<u32>()
        .ok()
        .filter(|value| (1..=63).contains(value) && number == value.to_string())
        .ok_or_else(|| "terminal invalide: un VT /dev/ttyN entre 1 et 63 est requis".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_virtual_terminal_paths_are_accepted() {
        assert!(validate_vt("/dev/tty1").is_ok());
        assert!(validate_vt("/dev/tty63").is_ok());
        for invalid in [
            "/dev/tty0",
            "/dev/tty64",
            "/dev/tty01",
            "/dev/pts/2",
            "/dev/tty1/../null",
            "/dev/tty",
        ] {
            assert!(validate_vt(invalid).is_err(), "{invalid}");
        }
    }
}
