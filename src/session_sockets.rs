//! Socket paths and cleanup for a BubbleSession-managed compositor.

use std::{
    fs::{self, OpenOptions},
    io,
    os::fd::AsRawFd,
    os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    path::Path,
};

pub(crate) fn wayland_socket_name(session_id: &str) -> io::Result<String> {
    if session_id.is_empty()
        || session_id.len() > 64
        || !session_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid managed Wayland session ID",
        ));
    }
    Ok(format!("wayland-bubblewm-{session_id}"))
}

/// Runs in an unprivileged helper after the guardian has stopped the scope.
pub fn cleanup_for_current_user(session_id: &str) -> io::Result<()> {
    let uid = unsafe { libc::getuid() };
    if uid == 0 || uid != unsafe { libc::geteuid() } {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "session socket cleanup requires an unprivileged user",
        ));
    }
    let socket_name = wayland_socket_name(session_id)?;
    let runtime = format!("/run/user/{uid}");
    let runtime = Path::new(&runtime);
    let metadata = match fs::symlink_metadata(runtime) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if !metadata.is_dir() || metadata.uid() != uid || metadata.mode() & 0o077 != 0 {
        return Err(io::Error::other("unsafe user runtime directory"));
    }

    let wayland = cleanup_wayland_socket(&runtime.join(socket_name), uid);
    let ipc = bubble_ipc::unix::cleanup_default_socket(runtime);
    match (wayland, ipc) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) => Err(io::Error::other(format!("Wayland: {error}"))),
        (Ok(()), Err(error)) => Err(io::Error::other(format!("IPC: {error}"))),
        (Err(wayland), Err(ipc)) => {
            Err(io::Error::other(format!("Wayland: {wayland}, IPC: {ipc}")))
        }
    }
}

fn cleanup_wayland_socket(path: &Path, uid: u32) -> io::Result<()> {
    // Following wayland-server's lock protocol prevents us from touching a
    // live display or a replacement lock opened by another server.
    let lock_path = path.with_extension("lock");
    let lock = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&lock_path)
    {
        Ok(lock) => lock,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let metadata = lock.metadata()?;
    if !metadata.is_file() || metadata.uid() != uid {
        return Ok(());
    }
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::WouldBlock {
            Ok(())
        } else {
            Err(error)
        };
    }
    let current = match fs::symlink_metadata(&lock_path) {
        Ok(current) => current,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if (current.dev(), current.ino()) != (metadata.dev(), metadata.ino()) {
        return Ok(());
    }
    match fs::symlink_metadata(path) {
        Ok(socket) if socket.file_type().is_socket() && socket.uid() == uid => {
            remove_if_present(path)?
        }
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    remove_if_present(&lock_path)
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn cleanup_removes_only_the_unlocked_managed_display() {
        let runtime = tempfile::tempdir().unwrap();
        let path = runtime.path().join(wayland_socket_name("c7").unwrap());
        let lock_path = path.with_extension("lock");
        let uid = unsafe { libc::geteuid() };
        let other_display = runtime.path().join("wayland-1");
        let _other_listener = UnixListener::bind(&other_display).unwrap();
        let listener = UnixListener::bind(&path).unwrap();
        let lock = fs::File::create(&lock_path).unwrap();
        assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) }, 0);

        cleanup_wayland_socket(&path, uid).unwrap();
        assert!(path.exists() && lock_path.exists());
        drop(listener);
        drop(lock);

        cleanup_wayland_socket(&path, uid).unwrap();
        assert!(!path.exists() && !lock_path.exists());
        assert!(other_display.exists());
        cleanup_wayland_socket(&path, uid).unwrap();
    }
}
