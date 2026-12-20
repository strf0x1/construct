//! Parent-death lifeline for spawned long-lived instances (#449).
//!
//! A spawner that wants a child to die with it creates an anonymous pipe and
//! passes the read end to the child as fd [`FD`] with [`ENV`] set. The
//! spawner keeps the write end for as long as it lives; the child watches
//! for EOF and shuts down gracefully. The kernel closes file descriptors on
//! process exit — including `SIGKILL` — so EOF is a reliable parent-death
//! signal with no polling and no PID bookkeeping.
//!
//! The write end is `CLOEXEC`, so grandchildren the spawner forks do not
//! inherit it and cannot keep the child alive after the spawner dies. The
//! read end is duplicated onto fd [`FD`] in `pre_exec`, which clears
//! `CLOEXEC` on the target, so it survives `exec`.
//!
//! This is opt-in: a child with no [`ENV`] (or an invalid fd) never watches
//! and behaves exactly as before. Installed daemons (systemd/launchd) never
//! get a lifeline, so their stay-up behaviour (ADR 0076, 0077) is unchanged.
//! Unix only; call sites gate on `cfg(unix)` and never watch elsewhere.

use std::io;
use std::os::unix::io::{FromRawFd, RawFd};
use std::os::unix::process::CommandExt;
use std::process::Command;

/// The fd the read end is passed on.
pub const FD: RawFd = 3;
/// The environment variable naming the fd, set by [`attach`].
pub const ENV: &str = "CONSTRUCT_LIFELINE_FD";

/// The spawner's half of a lifeline: the pipe's write end. Dropping it (or
/// the spawner exiting) closes the end and the child sees EOF. The field is
/// never read; holding it open is the whole point.
pub struct Lifeline {
    _write: std::fs::File,
}

/// Create a pipe and attach it to `cmd`: the child gets the read end as fd
/// [`FD`] and [`ENV`] set to its number. Keep the returned [`Lifeline`] for
/// as long as the child should live.
pub fn attach(cmd: &mut Command) -> io::Result<Lifeline> {
    let (read_fd, write_fd) = pipe()?;
    cmd.env(ENV, FD.to_string());
    // SAFETY: `pre_exec` runs in the child after fork, before exec; only
    // async-signal-safe calls are made. `read_fd`/`write_fd` are valid fds
    // inherited from the parent.
    unsafe {
        cmd.pre_exec(move || {
            if read_fd == FD {
                // dup2(fd, fd) is a no-op that keeps CLOEXEC; clear it so
                // the read end survives exec.
                if libc::fcntl(FD, libc::F_SETFD, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
            } else {
                if libc::dup2(read_fd, FD) < 0 {
                    return Err(io::Error::last_os_error());
                }
                libc::close(read_fd);
            }
            Ok(())
        });
    }
    Ok(Lifeline { _write: unsafe { std::fs::File::from_raw_fd(write_fd) } })
}

/// Create a pipe with both ends `CLOEXEC` (the child duplicates the read end
/// onto [`FD`], clearing `CLOEXEC` there; the write end stays `CLOEXEC`).
fn pipe() -> io::Result<(RawFd, RawFd)> {
    let mut fds = [0 as RawFd; 2];
    // SAFETY: `pipe` writes two fds into `fds` on success.
    // `pipe2` is not bound in `libc` on macOS, so set CLOEXEC by hand.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both fds were just created by `pipe`.
    for fd in fds {
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            unsafe {
                libc::close(fds[0]);
                libc::close(fds[1]);
            }
            return Err(io::Error::last_os_error());
        }
    }
    Ok((fds[0], fds[1]))
}

/// Resolve when the spawner holding the write end is gone (EOF on fd
/// [`FD`]), or never if this process has no lifeline. A child that was
/// spawned without [`attach`] — a manual peer, an installed daemon — has no
/// [`ENV`] and this returns `false` immediately.
pub async fn wait_for_death() -> bool {
    let Some(fd) = std::env::var(ENV).ok().and_then(|v| v.parse::<RawFd>().ok()) else {
        return false;
    };
    if fd < 0 {
        return false;
    }
    wait_for_eof(fd).await
}

/// Resolve when `fd` reaches EOF. Takes ownership of `fd` and closes it.
async fn wait_for_eof(fd: RawFd) -> bool {
    // SAFETY: `fcntl` only queries/sets flags on `fd`; a bad fd returns -1.
    if unsafe { libc::fcntl(fd, libc::F_GETFD) } < 0 {
        return false;
    }
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return false;
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return false;
    }
    // SAFETY: ownership of `fd` moves into the File; it is closed on drop.
    let mut file = tokio::fs::File::from_std(unsafe { std::fs::File::from_raw_fd(fd) });
    let mut buf = [0u8; 1];
    loop {
        match tokio::io::AsyncReadExt::read(&mut file, &mut buf).await {
            Ok(0) => return true,
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            Err(_) => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_lifeline_env_means_no_watch() {
        unsafe { std::env::remove_var(ENV) };
        let rt = tokio::runtime::Runtime::new().unwrap();
        assert!(!rt.block_on(wait_for_death()));
    }

    #[test]
    fn invalid_fd_means_no_watch() {
        unsafe { std::env::set_var(ENV, "9999") };
        let rt = tokio::runtime::Runtime::new().unwrap();
        assert!(!rt.block_on(wait_for_death()));
        unsafe { std::env::remove_var(ENV) };
    }

    #[test]
    fn attach_passes_fd_and_env_to_child() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", &format!("test \"${{{ENV}}}\" = {FD} && test -e /dev/fd/{FD}")]);
        let _lifeline = attach(&mut cmd).unwrap();
        let status = cmd.status().unwrap();
        assert!(status.success(), "child did not see fd {FD} with {ENV} set");
    }

    #[test]
    fn eof_on_read_end_resolves_wait() {
        // Watch the pipe's read end directly: no fd 3, no env, so this
        // cannot disturb other tests sharing the process.
        let (read_fd, write_fd) = pipe().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let handle = rt.spawn(async move { wait_for_eof(read_fd).await });
        // Give the watcher a moment to block on the pipe, then drop the
        // write end: EOF must resolve it.
        std::thread::sleep(std::time::Duration::from_millis(50));
        drop(unsafe { std::fs::File::from_raw_fd(write_fd) });
        assert!(rt.block_on(handle).unwrap());
    }
}
