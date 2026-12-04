//! Crash recovery for a logind scope approved by the session supervisor.

use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Read, Write},
    os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
        net::UnixStream,
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const PIDFD_MARKER: &[u8; 8] = b"BUBPIDF1";
const ARM_MARKER: &[u8; 8] = b"BUBARM01";
const ARMED_MARKER: &[u8; 8] = b"BUBRDY01";
const COMPLETE_MARKER: &[u8; 8] = b"BUBDON01";
const WORKER_CRASH_MARKER: &[u8; 8] = b"BUBCRS01";
const MAX_SCOPE_LEN: usize = 128;
const MAX_RECOVERY_RECORD_LEN: u64 = 256;
const MAX_UNIT_COMPONENT: usize = 64;
const RECOVERY_DIR: &str = "/run/bubblewm";
const SESSION_BINARY: &str = "/usr/bin/bubblewm-session";
const ARM_TIMEOUT: Duration = Duration::from_secs(5);
const SOCKET_CLEANUP_TIMEOUT: Duration = Duration::from_secs(2);
const WORKER_GRACE: Duration = Duration::from_secs(10);
const STOP_TIMEOUT: Duration = Duration::from_secs(15);
const STOP_RETRY_DELAY: Duration = Duration::from_secs(2);
const MAX_STOP_RETRY_DELAY: Duration = Duration::from_secs(30);
const RECOVERY_WAIT: Duration = Duration::from_secs(45);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardianCompletion {
    ScopeStopped,
    WorkerCrashed,
}

/// The worker's supervisor and guardian share the locked open file. A new
/// greeter can open the same VT only after both have released it.
pub struct VtRecoveryLock {
    file: File,
    vt: u32,
}

impl VtRecoveryLock {
    pub fn acquire(vt: u32) -> io::Result<Self> {
        if !(1..=63).contains(&vt) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid VT number",
            ));
        }
        match DirBuilder::new().mode(0o700).create(RECOVERY_DIR) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        let metadata = fs::symlink_metadata(RECOVERY_DIR)?;
        if !metadata.is_dir() || metadata.uid() != 0 || metadata.mode() & 0o077 != 0 {
            return Err(io::Error::other("unsafe BubbleSession recovery directory"));
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(Path::new(RECOVERY_DIR).join(format!("tty{vt}.lock")))?;
        validate_lock_file(&file)?;
        let started = Instant::now();
        loop {
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                break;
            }
            let error = io::Error::last_os_error();
            if !matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) {
                return Err(error);
            }
            if started.elapsed() >= RECOVERY_WAIT {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "session recovery is still running",
                ));
            }
            thread::sleep(Duration::from_millis(50));
        }
        let lock = Self { file, vt };
        if let Some(pending) = lock.load_pending()? {
            // A live guardian owns the same flock. Once we acquire it, a
            // remaining record means cleanup was interrupted.
            eprintln!(
                "BubbleSession: resuming interrupted recovery for {} on tty{vt}",
                pending.scope
            );
            pending.wait_for_pam_worker();
            retry_scope_stop(&pending.scope);
            lock.finish_recovery(&pending)?;
        } else if lock.file.metadata()?.len() != 0 {
            // A legacy or damaged marker has no trusted scope to target.
            return Err(io::Error::other(
                "the previous session cleanup was not confirmed",
            ));
        }
        Ok(lock)
    }

    fn pending_path(&self) -> PathBuf {
        Path::new(RECOVERY_DIR).join(format!("tty{}.pending", self.vt))
    }

    fn load_pending(&self) -> io::Result<Option<PendingRecovery>> {
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.pending_path())
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        validate_lock_file(&file)?;
        let mut record = String::new();
        file.take(MAX_RECOVERY_RECORD_LEN + 1)
            .read_to_string(&mut record)?;
        PendingRecovery::parse(&record).map(Some)
    }

    fn save_pending(&self, pending: &PendingRecovery) -> io::Result<()> {
        let path = self.pending_path();
        let temporary = path.with_extension("pending.tmp");
        match fs::remove_file(&temporary) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        writeln!(
            file,
            "BUBREC01 {} {} {}",
            pending.uid, pending.worker_pid, pending.scope
        )?;
        // Publish a complete record before the guardian can arm the worker.
        fs::rename(temporary, path)?;
        self.file.set_len(1)
    }

    fn finish_recovery(&self, pending: &PendingRecovery) -> io::Result<()> {
        let session_id = pending
            .scope
            .strip_prefix("session-")
            .and_then(|name| name.strip_suffix(".scope"))
            .expect("validated logind scope name");
        if let Err(error) = run_socket_cleanup(pending.uid, session_id) {
            eprintln!(
                "BubbleSession: socket cleanup for {} failed: {error}",
                pending.scope
            );
        }
        // If killed between these operations, the record still lets the next
        // owner repeat cleanup. Removing it last commits completion.
        self.file.set_len(0)?;
        fs::remove_file(self.pending_path())
    }
}

struct PendingRecovery {
    uid: u32,
    worker_pid: libc::pid_t,
    scope: String,
}

impl PendingRecovery {
    fn parse(record: &str) -> io::Result<Self> {
        fn invalid_record() -> io::Error {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid BubbleSession recovery record",
            )
        }
        if record.len() as u64 > MAX_RECOVERY_RECORD_LEN || !record.ends_with('\n') {
            return Err(invalid_record());
        }
        let mut fields = record.split_ascii_whitespace();
        if fields.next() != Some("BUBREC01") {
            return Err(invalid_record());
        }
        let uid = fields
            .next()
            .and_then(|field| field.parse::<u32>().ok())
            .filter(|uid| *uid != 0 && *uid != u32::MAX)
            .ok_or_else(invalid_record)?;
        let worker_pid = fields
            .next()
            .and_then(|field| field.parse::<libc::pid_t>().ok())
            .filter(|pid| *pid > 1)
            .ok_or_else(invalid_record)?;
        let scope = fields.next().ok_or_else(invalid_record)?;
        if fields.next().is_some() {
            return Err(invalid_record());
        }
        validate_scope_name(scope)?;
        Ok(Self {
            uid,
            worker_pid,
            scope: scope.to_owned(),
        })
    }

    fn wait_for_pam_worker(&self) {
        // A recorded PID may have been reused. Wait only if logind still
        // associates it with this scope. The scope stop handles remaining
        // processes, without signalling a PID loaded from the record.
        if let Ok(worker) = PidFd::open(self.worker_pid)
            && let Ok(session) = crate::logind::resolve_session_for_pid(self.worker_pid as u32)
            && session.scope == self.scope
            && session.identity.uid == self.uid
            && let Err(error) = worker.wait_exit(WORKER_GRACE)
        {
            eprintln!("BubbleSession: could not wait for the PAM worker: {error}");
        }
    }
}

fn validate_lock_file(file: &File) -> io::Result<()> {
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.uid() != 0 || metadata.mode() & 0o077 != 0 {
        return Err(io::Error::other("unsafe BubbleSession recovery lock"));
    }
    Ok(())
}

/// Uses a separate systemd unit so restarting the greeter service cannot
/// kill the process responsible for cleaning up the old user session.
pub struct SessionGuardian {
    channel: UnixStream,
    launcher: Child,
}

impl SessionGuardian {
    pub fn start(
        worker_pid: libc::pid_t,
        session: &crate::logind::ResolvedLogindSession,
        lock: &VtRecoveryLock,
    ) -> io::Result<Self> {
        validate_scope_name(&session.scope)?;
        let pidfd = PidFd::open(worker_pid)?;
        let (channel, endpoint) = UnixStream::pair()?;
        channel.set_read_timeout(Some(ARM_TIMEOUT))?;
        channel.set_write_timeout(Some(ARM_TIMEOUT))?;
        lock.save_pending(&PendingRecovery {
            uid: session.identity.uid,
            worker_pid,
            scope: session.scope.clone(),
        })?;
        let launcher = Command::new("/usr/bin/systemd-run")
            .args(["--quiet", "--pipe", "--collect", "--service-type=exec"])
            .arg(format!("--unit=bubblewm-guardian-{worker_pid}.service"))
            .args([SESSION_BINARY, "--guardian"])
            .arg(lock.vt.to_string())
            .env_clear()
            .stdin(Stdio::from(OwnedFd::from(endpoint)))
            .stdout(Stdio::from(lock.file.try_clone()?))
            .spawn()?;
        let mut guardian = Self { channel, launcher };
        send_pidfd(&guardian.channel, &pidfd)?;
        send_arm(&mut guardian.channel, &session.scope)?;
        receive_armed(&mut guardian.channel)?;
        Ok(guardian)
    }

    pub fn complete(mut self, completion: GuardianCompletion) -> io::Result<()> {
        send_completion(&mut self.channel, completion)?;
        let timeout = match completion {
            GuardianCompletion::ScopeStopped => ARM_TIMEOUT,
            GuardianCompletion::WorkerCrashed => {
                ARM_TIMEOUT + WORKER_GRACE + STOP_TIMEOUT + SOCKET_CLEANUP_TIMEOUT
            }
        };
        let started = Instant::now();
        loop {
            if let Some(status) = self.launcher.try_wait()? {
                return if status.success() {
                    Ok(())
                } else {
                    Err(io::Error::other(format!(
                        "session guardian exited with {status}"
                    )))
                };
            }
            if started.elapsed() >= timeout {
                // The launcher is separate from the actual guardian.
                let _ = self.launcher.kill();
                let _ = self.launcher.wait();
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "session guardian did not exit",
                ));
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Entry point of the transient root service. stdin is the private socket,
/// stdout is the VT lock, and diagnostics go to stderr.
pub fn run_guardian(vt: u32) -> io::Result<()> {
    if unsafe { libc::geteuid() } != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "guardian requires root",
        ));
    }
    for fd in [libc::STDIN_FILENO, libc::STDOUT_FILENO] {
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    // SAFETY: the guardian owns these two inherited descriptors and never
    // uses Rust's process stdin or stdout streams.
    let mut channel = UnixStream::from(unsafe { OwnedFd::from_raw_fd(libc::STDIN_FILENO) });
    let file = File::from(unsafe { OwnedFd::from_raw_fd(libc::STDOUT_FILENO) });
    validate_lock_file(&file)?;
    let lock = VtRecoveryLock { file, vt };
    channel.set_read_timeout(Some(ARM_TIMEOUT))?;
    channel.set_write_timeout(Some(ARM_TIMEOUT))?;
    let worker = receive_pidfd(&mut channel)?;
    let scope = receive_arm(&mut channel)?;
    let pending = lock
        .load_pending()?
        .filter(|pending| pending.scope == scope)
        .ok_or_else(|| io::Error::other("guardian scope does not match the recovery record"))?;
    let recovery = match send_armed(&mut channel)
        .and_then(|()| channel.set_read_timeout(None))
        .and_then(|()| receive_completion(&mut channel))
    {
        Ok(GuardianCompletion::ScopeStopped) => None,
        Ok(GuardianCompletion::WorkerCrashed) => Some("PAM worker crashed".to_owned()),
        Err(error) => Some(error.to_string()),
    };
    if let Some(reason) = recovery {
        eprintln!("BubbleSession guardian: recovery started for {scope}: {reason}");
        if !worker.wait_exit(WORKER_GRACE)? {
            eprintln!("BubbleSession guardian: PAM worker timed out; stopping {scope}");
            // A stopped worker may not handle the scope's initial SIGTERM.
            // End the exact worker before waiting for systemd to stop the scope.
            if let Err(error) = worker.force_kill() {
                eprintln!("BubbleSession guardian: cannot force the PAM worker to exit: {error}");
            }
        }
        retry_scope_stop(&scope);
    }

    // Both paths reach here after the scope has stopped. Keep the VT lock
    // until the unprivileged helper has attempted to reclaim the sockets.
    lock.finish_recovery(&pending)
}

fn retry_scope_stop(scope: &str) {
    // The caller keeps the VT lock and recovery record throughout retries.
    let mut retry_delay = STOP_RETRY_DELAY;
    while let Err(error) = crate::logind::stop_session_scope(scope, STOP_TIMEOUT) {
        eprintln!(
            "BubbleSession guardian: could not stop {scope}: {error}. Retrying in {}s",
            retry_delay.as_secs()
        );
        thread::sleep(retry_delay);
        retry_delay = (retry_delay * 2).min(MAX_STOP_RETRY_DELAY);
    }
    eprintln!("BubbleSession guardian: {scope} is inactive");
}

fn run_socket_cleanup(uid: u32, session_id: &str) -> io::Result<()> {
    // SAFETY: the guardian is single-threaded. Copy the GID from libc's
    // passwd record before starting the child.
    let gid = unsafe { libc::getpwuid(uid).as_ref() }
        .map(|account| account.pw_gid)
        .filter(|gid| *gid != u32::MAX)
        .ok_or_else(|| io::Error::other("could not look up the session user's primary group"))?;
    let mut child = Command::new(SESSION_BINARY)
        .args(["--clean-sockets", session_id])
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .uid(uid)
        .gid(gid)
        .spawn()?;
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!(
                    "socket cleanup helper exited with {status}"
                )))
            };
        }
        if started.elapsed() >= SOCKET_CLEANUP_TIMEOUT {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "socket cleanup helper timed out",
            ));
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// An owned Linux pidfd referring to one exact process instance.
pub struct PidFd(OwnedFd);

impl PidFd {
    /// Opens a pidfd for a positive PID. The returned descriptor is CLOEXEC.
    pub fn open(pid: libc::pid_t) -> io::Result<Self> {
        if pid <= 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "worker PID must be positive",
            ));
        }
        #[cfg(target_os = "linux")]
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0_u32) as RawFd };
        #[cfg(not(target_os = "linux"))]
        let fd = -1;
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: pidfd_open returned a new owned descriptor.
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        let flags = unsafe { libc::fcntl(owned.as_raw_fd(), libc::F_GETFD) };
        if flags < 0
            || unsafe { libc::fcntl(owned.as_raw_fd(), libc::F_SETFD, flags | libc::FD_CLOEXEC) }
                < 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(owned))
    }

    /// Waits for process exit without consuming or closing the pidfd.
    pub fn wait_exit(&self, timeout: Duration) -> io::Result<bool> {
        let started = Instant::now();
        let mut pollfd = libc::pollfd {
            fd: self.0.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        loop {
            let remaining = timeout.saturating_sub(started.elapsed());
            let millis = remaining.as_millis().min(i32::MAX as u128) as i32;
            let result = unsafe { libc::poll(&mut pollfd, 1, millis) };
            if result > 0 {
                if pollfd.revents & (libc::POLLIN | libc::POLLHUP) != 0 {
                    return Ok(true);
                }
                if pollfd.revents & (libc::POLLERR | libc::POLLNVAL) != 0 {
                    return Err(io::Error::other(
                        "pidfd poll reported an invalid descriptor",
                    ));
                }
                return Ok(false);
            }
            if result == 0 {
                return Ok(false);
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
            if started.elapsed() >= timeout {
                return Ok(false);
            }
        }
    }

    fn force_kill(&self) -> io::Result<()> {
        // SAFETY: the pidfd names the original worker, including across PID
        // reuse. A null siginfo pointer requests a standard SIGKILL.
        let result = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.as_raw_fd(),
                libc::SIGKILL,
                std::ptr::null::<libc::siginfo_t>(),
                0_u32,
            )
        };
        if result == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) {
            return Ok(());
        }
        Err(error)
    }

    fn as_raw_fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

/// Transfers exactly one pidfd over a private Unix stream using SCM_RIGHTS.
pub fn send_pidfd(mut channel: &UnixStream, pidfd: &PidFd) -> io::Result<()> {
    let mut marker = *PIDFD_MARKER;
    let mut iov = libc::iovec {
        iov_base: marker.as_mut_ptr().cast(),
        iov_len: marker.len(),
    };
    let mut control = [0_usize; 8];
    let space = unsafe { libc::CMSG_SPACE(std::mem::size_of::<RawFd>() as u32) as usize };
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut iov;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = space;
    unsafe {
        let header = libc::CMSG_FIRSTHDR(&message);
        if header.is_null() {
            return Err(io::Error::other("cannot allocate SCM_RIGHTS header"));
        }
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<RawFd>() as u32) as usize;
        std::ptr::write_unaligned(libc::CMSG_DATA(header).cast::<RawFd>(), pidfd.as_raw_fd());
    }

    let sent = unsafe { libc::sendmsg(channel.as_raw_fd(), &message, libc::MSG_NOSIGNAL) };
    if sent < 0 {
        return Err(io::Error::last_os_error());
    }
    if sent == 0 {
        return Err(io::Error::new(
            io::ErrorKind::WriteZero,
            "empty pidfd transfer",
        ));
    }
    channel.write_all(&marker[sent as usize..])
}

/// Receives one pidfd and rejects missing, truncated, or unexpected ancillary data.
pub fn receive_pidfd(channel: &mut UnixStream) -> io::Result<PidFd> {
    let mut marker = [0_u8; PIDFD_MARKER.len()];
    let mut iov = libc::iovec {
        iov_base: marker.as_mut_ptr().cast(),
        iov_len: marker.len(),
    };
    let mut control = [0_usize; 8];
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut iov;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = std::mem::size_of_val(&control);

    let received = unsafe {
        libc::recvmsg(
            channel.as_raw_fd(),
            &mut message,
            libc::MSG_CMSG_CLOEXEC | libc::MSG_WAITALL,
        )
    };
    if received < 0 {
        return Err(io::Error::last_os_error());
    }
    if received == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "pidfd transfer channel closed",
        ));
    }
    let mut received_fd = None;
    let mut ancillary_invalid = message.msg_flags & libc::MSG_CTRUNC != 0;
    let mut header_count = 0_usize;
    unsafe {
        let mut header = libc::CMSG_FIRSTHDR(&message);
        while !header.is_null() {
            header_count += 1;
            if (*header).cmsg_level == libc::SOL_SOCKET && (*header).cmsg_type == libc::SCM_RIGHTS {
                let minimum = libc::CMSG_LEN(0) as usize;
                if (*header).cmsg_len < minimum {
                    ancillary_invalid = true;
                } else {
                    let payload_len = (*header).cmsg_len - minimum;
                    if payload_len == 0 || payload_len % std::mem::size_of::<RawFd>() != 0 {
                        ancillary_invalid = true;
                    } else {
                        let count = payload_len / std::mem::size_of::<RawFd>();
                        let data = libc::CMSG_DATA(header).cast::<RawFd>();
                        for index in 0..count {
                            let fd = std::ptr::read_unaligned(data.add(index));
                            if received_fd.is_none() && count == 1 && header_count == 1 {
                                received_fd = Some(fd);
                            } else {
                                libc::close(fd);
                                ancillary_invalid = true;
                            }
                        }
                    }
                }
            } else {
                ancillary_invalid = true;
            }
            header = libc::CMSG_NXTHDR(&message, header);
        }
    }

    if ancillary_invalid || header_count != 1 || received_fd.is_none() {
        if let Some(fd) = received_fd {
            unsafe { libc::close(fd) };
        }
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid pidfd transfer frame or ancillary data",
        ));
    }

    let fd = received_fd.expect("validated pidfd descriptor");
    // SAFETY: the single SCM_RIGHTS descriptor is now owned by this process.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    channel.read_exact(&mut marker[received as usize..])?;
    if &marker != PIDFD_MARKER {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid pidfd transfer marker",
        ));
    }
    let flags = unsafe { libc::fcntl(owned.as_raw_fd(), libc::F_GETFD) };
    if flags < 0
        || unsafe { libc::fcntl(owned.as_raw_fd(), libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(PidFd(owned))
}

/// Accepts only the canonical logind session scope unit-name shape.
pub fn validate_scope_name(scope: &str) -> io::Result<()> {
    let component = scope
        .strip_prefix("session-")
        .and_then(|s| s.strip_suffix(".scope"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid logind scope name"))?;
    if component.is_empty()
        || component.len() > MAX_UNIT_COMPONENT
        || !component
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        || scope.len() > MAX_SCOPE_LEN
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid logind scope name",
        ));
    }
    Ok(())
}

/// Sends a bounded arm request containing only a validated scope name.
pub fn send_arm(channel: &mut UnixStream, scope: &str) -> io::Result<()> {
    validate_scope_name(scope)?;
    channel.write_all(ARM_MARKER)?;
    channel.write_all(&(scope.len() as u16).to_be_bytes())?;
    channel.write_all(scope.as_bytes())
}

/// Reads and validates the bounded arm request.
pub fn receive_arm(channel: &mut UnixStream) -> io::Result<String> {
    let mut marker = [0_u8; 8];
    channel.read_exact(&mut marker)?;
    if &marker != ARM_MARKER {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid guardian arm marker",
        ));
    }
    let mut length = [0_u8; 2];
    channel.read_exact(&mut length)?;
    let length = u16::from_be_bytes(length) as usize;
    if length == 0 || length > MAX_SCOPE_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid guardian scope length",
        ));
    }
    let mut bytes = vec![0_u8; length];
    channel.read_exact(&mut bytes)?;
    let scope = String::from_utf8(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "scope is not UTF-8"))?;
    validate_scope_name(&scope)?;
    Ok(scope)
}

pub fn send_armed(channel: &mut UnixStream) -> io::Result<()> {
    channel.write_all(ARMED_MARKER)
}
pub fn receive_armed(channel: &mut UnixStream) -> io::Result<()> {
    let mut marker = [0_u8; 8];
    channel.read_exact(&mut marker)?;
    if &marker == ARMED_MARKER {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "guardian did not acknowledge arming",
        ))
    }
}
fn send_completion(channel: &mut UnixStream, completion: GuardianCompletion) -> io::Result<()> {
    let marker = match completion {
        GuardianCompletion::ScopeStopped => COMPLETE_MARKER,
        GuardianCompletion::WorkerCrashed => WORKER_CRASH_MARKER,
    };
    channel.write_all(marker)
}

fn receive_completion(channel: &mut UnixStream) -> io::Result<GuardianCompletion> {
    let mut marker = [0_u8; 8];
    channel.read_exact(&mut marker)?;
    match &marker {
        COMPLETE_MARKER => Ok(GuardianCompletion::ScopeStopped),
        WORKER_CRASH_MARKER => Ok(GuardianCompletion::WorkerCrashed),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid guardian completion marker",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn pending_record_requires_a_complete_validated_scope_identity() {
        let pending = PendingRecovery::parse("BUBREC01 1001 4242 session-c7.scope\n").unwrap();
        assert_eq!(pending.uid, 1001);
        assert_eq!(pending.worker_pid, 4242);
        assert_eq!(pending.scope, "session-c7.scope");

        for invalid in [
            "BUBREC01 1001 4242 session-c7.scope",
            "BUBREC01 0 4242 session-c7.scope\n",
            "BUBREC01 1001 0 session-c7.scope\n",
            "BUBREC01 1001 4242 user-1001.slice\n",
            "BUBREC01 1001 4242 session-c7.scope extra\n",
        ] {
            assert!(PendingRecovery::parse(invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn validates_only_session_scope_names() {
        for valid in [
            "session-c1.scope",
            "session-abc_123.scope",
            "session-4-test.scope",
        ] {
            assert!(validate_scope_name(valid).is_ok(), "{valid}");
        }
        for invalid in [
            "",
            "user-1000.slice",
            "session-.scope",
            "session-a/b.scope",
            "session-../x.scope",
            "session-a.scope.extra",
            "session-a;stop.scope",
        ] {
            assert!(validate_scope_name(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn arm_frame_round_trips_a_validated_scope() {
        let (mut sender, mut receiver) = UnixStream::pair().unwrap();
        let thread = thread::spawn(move || send_arm(&mut sender, "session-c1.scope").unwrap());
        assert_eq!(receive_arm(&mut receiver).unwrap(), "session-c1.scope");
        thread.join().unwrap();
    }

    #[test]
    fn rejects_invalid_arm_scope_before_sending() {
        let (mut sender, _receiver) = UnixStream::pair().unwrap();
        assert!(send_arm(&mut sender, "user-1000.slice").is_err());
    }

    #[test]
    fn completion_frame_distinguishes_scope_stop_from_worker_crash() {
        let (mut sender, mut receiver) = UnixStream::pair().unwrap();
        for completion in [
            GuardianCompletion::ScopeStopped,
            GuardianCompletion::WorkerCrashed,
        ] {
            send_completion(&mut sender, completion).unwrap();
            assert_eq!(receive_completion(&mut receiver).unwrap(), completion);
        }
    }

    #[test]
    fn pidfd_transfer_preserves_a_live_process_reference() {
        let child = std::process::Command::new("/bin/sleep")
            .arg("0.1")
            .spawn()
            .unwrap();
        let pidfd = PidFd::open(child.id() as libc::pid_t).unwrap();
        let (sender, mut receiver) = UnixStream::pair().unwrap();
        send_pidfd(&sender, &pidfd).unwrap();
        let received = receive_pidfd(&mut receiver).unwrap();
        assert!(!received.wait_exit(Duration::ZERO).unwrap());
        let mut child = child;
        child.wait().unwrap();
        assert!(received.wait_exit(Duration::from_secs(1)).unwrap());
    }

    #[test]
    fn pidfd_can_force_a_stopped_worker_to_exit() {
        use std::os::unix::process::ExitStatusExt;

        let mut child = Command::new("/bin/sh")
            .args(["-c", "kill -STOP $$"])
            .spawn()
            .unwrap();
        let pid = child.id() as libc::pid_t;
        let pidfd = PidFd::open(pid).unwrap();
        let mut status = 0;
        assert_eq!(
            unsafe { libc::waitpid(pid, &mut status, libc::WUNTRACED) },
            pid
        );
        assert!(libc::WIFSTOPPED(status));
        assert!(!pidfd.wait_exit(Duration::ZERO).unwrap());
        pidfd.force_kill().unwrap();
        assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGKILL));
        pidfd.force_kill().unwrap();
    }
}
