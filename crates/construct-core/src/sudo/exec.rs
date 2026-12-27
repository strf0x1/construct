//! Host-side direct `execve` of `/usr/bin/sudo` for one authentication attempt
//! (#519, ADR 0091).
//!
//! The design choice: spawn `/usr/bin/sudo` directly via
//! `tokio::process::Command::new` (never a shell wrapper), pass `-S -k -p
//! <internal-sentinel> [safe-flags] -- <command>`, write `password + "\n"` to
//! the private stdin pipe, close stdin immediately, zeroize the buffer, strip
//! `<internal-sentinel>` from stderr, and distinguish wrong-password auth
//! failure from an ordinary non-zero command exit code.
//!
//! Two bounds keep the host process safe: the child's environment is scrubbed
//! of credentials (the broker runs outside the sandbox, where that scrub
//! normally happens), and each output pipe is read to a cap, so a chatty
//! command cannot grow the broker without limit.

use super::parse::Parsed;
use super::protocol::Response;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;
use zeroize::Zeroizing;

static NEXT_SENTINEL: AtomicU64 = AtomicU64::new(1);

/// Bytes kept from one output pipe before the rest is drained and dropped.
/// The reply frame is JSON capped at `protocol::MAX_FRAME`, so anything past
/// this could not reach the model whole; buffering it would only risk the
/// host process, which runs the broker outside the sandbox's memory cap.
const STREAM_CAP: usize = 4 * 1024 * 1024;

/// Result of one host `/usr/bin/sudo` attempt.
pub(super) enum Attempt {
    /// Sudo rejected the password and wants another try.
    AuthFailed,
    /// The turn was cancelled while the attempt was in flight.
    Cancelled,
    /// The command ran (or sudo failed for a non-password reason such as not
    /// in sudoers or a spawn error).
    Finished(Response),
}

pub(super) async fn run_attempt(
    sudo_bin: &Path,
    cwd: &Path,
    parsed: &Parsed,
    password: &Zeroizing<String>,
    extra_stdin: &[u8],
    mut cancel: watch::Receiver<bool>,
) -> Attempt {
    let seq = NEXT_SENTINEL.fetch_add(1, Ordering::Relaxed);
    let sentinel = format!("__CONSTRUCT_SUDO_PROMPT_{}_{}_{seq}__", std::process::id(), crate::clock::now_nanos());
    let argv = parsed.host_argv(&sentinel);

    let mut cmd = tokio::process::Command::new(sudo_bin);
    cmd.args(&argv)
        .current_dir(cwd)
        .env_remove("SUDO_ASKPASS")
        .env_remove(super::BROKER_ENV)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // The broker runs on the host, where the sandbox's env scrub does not
    // reach: strip credential-shaped variables so a SETENV sudoers rule
    // (`sudo -E env`) or a command that dumps its environment cannot expose
    // the harness's keys to the model.
    crate::sandbox::scrub_env(&mut cmd, &[]);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return Attempt::Finished(Response::error(format!(
                "construct sudo broker: spawn {}: {e}",
                sudo_bin.display()
            )));
        }
    };

    // Write password + newline (+ optional piped stdin) directly to the private
    // pipe FD, close immediately, and zeroize the in-memory payload buffer.
    // Known limit: when this password is wrong, sudo's own `-S` retry loop
    // reads the following piped-stdin lines as further guesses, so a piped
    // payload can burn a few extra attempts (bounded by sudo's `passwd_tries`)
    // without the user typing them.
    let mut payload = Zeroizing::new(Vec::with_capacity(password.len() + 1 + extra_stdin.len()));
    payload.extend_from_slice(password.as_bytes());
    payload.push(b'\n');
    payload.extend_from_slice(extra_stdin);
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&payload).await;
        let _ = stdin.flush().await;
        drop(stdin);
    }
    drop(payload);

    // Drain both pipes concurrently — each capped — and reap the child.
    // Cancellation drops the child (`kill_on_drop`), which closes the pipes
    // and unblocks the reads.
    let drained = tokio::select! {
        res = drain(&mut child) => res,
        Ok(_) = cancel.wait_for(|c| *c) => return Attempt::Cancelled,
    };

    let (stdout, stderr, status) = match drained {
        Ok(t) => t,
        Err(e) => {
            return Attempt::Finished(Response::error(format!(
                "construct sudo broker: wait {}: {e}",
                sudo_bin.display()
            )));
        }
    };

    let exit = status.code().unwrap_or(1);
    let (stderr, sentinel_count) = strip_sentinel(&stderr, &sentinel);
    if is_auth_failure(exit, sentinel_count, &stderr) {
        return Attempt::AuthFailed;
    }

    Attempt::Finished(Response { stdout, stderr, exit })
}

/// Read both pipes to EOF (concurrently, each capped) and reap the child.
async fn drain(child: &mut tokio::process::Child) -> std::io::Result<(Vec<u8>, Vec<u8>, std::process::ExitStatus)> {
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (out_res, err_res) = tokio::join!(read_capped(stdout), read_capped(stderr));
    let (mut out, out_over) = out_res?;
    let (mut err, err_over) = err_res?;
    if out_over {
        out.extend_from_slice(truncation_note("stdout").as_bytes());
    }
    if err_over {
        err.extend_from_slice(truncation_note("stderr").as_bytes());
    }
    let status = child.wait().await?;
    Ok((out, err, status))
}

/// Read one pipe to EOF, keeping at most `STREAM_CAP` bytes; the rest is
/// drained and dropped so the command never blocks on a full pipe.
async fn read_capped(mut pipe: Option<impl AsyncRead + Unpin>) -> std::io::Result<(Vec<u8>, bool)> {
    let mut buf = Vec::new();
    let mut over = false;
    let mut chunk = [0u8; 8192];
    while let Some(p) = pipe.as_mut() {
        match p.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => {
                let room = STREAM_CAP.saturating_sub(buf.len());
                let take = n.min(room);
                buf.extend_from_slice(&chunk[..take]);
                over |= take < n;
            }
            Err(e) => return Err(e),
        }
    }
    Ok((buf, over))
}

fn truncation_note(stream: &str) -> String {
    format!("\n[construct sudo broker: {stream} truncated at {STREAM_CAP} bytes]\n")
}

/// Remove every exact occurrence of `sentinel` from `stderr` and return
/// `(cleaned_bytes, sentinel_count)`.
pub(super) fn strip_sentinel(stderr: &[u8], sentinel: &str) -> (Vec<u8>, usize) {
    let needle = sentinel.as_bytes();
    if needle.is_empty() || stderr.len() < needle.len() {
        return (stderr.to_vec(), 0);
    }
    let mut out = Vec::with_capacity(stderr.len());
    let mut i = 0;
    let mut count = 0;
    while i < stderr.len() {
        if stderr.get(i..i + needle.len()) == Some(needle) {
            count += 1;
            i += needle.len();
        } else {
            out.push(stderr[i]);
            i += 1;
        }
    }
    (out, count)
}

/// True when `sudo` failed specifically because the supplied password was wrong.
///
/// A command that authenticated and then exited non-zero (e.g. `sudo false`)
/// emits the prompt sentinel at most once and prints no sudo retry diagnostic.
///
/// Known limit: sudo's prompt and the command share one stderr, so a command
/// that echoes sudo's retry wording ("Sorry, try again") and exits non-zero
/// after a *correct* password is classified as an auth failure and re-run (up
/// to `MAX_ATTEMPTS` times, duplicating side effects). The retry is bounded
/// and the password never leaks; separating sudo's diagnostics from the
/// command's would need two pipes, which a single `-- command` cannot give.
pub(super) fn is_auth_failure(exit: i32, sentinel_count: usize, stripped_stderr: &[u8]) -> bool {
    if exit == 0 || sentinel_count == 0 {
        return false;
    }
    if sentinel_count >= 2 {
        return true;
    }
    let text = String::from_utf8_lossy(stripped_stderr).to_ascii_lowercase();
    text.contains("sorry, try again")
        || text.contains("incorrect password attempt")
        || text.contains("authentication failure")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[tokio::test]
    async fn read_capped_stops_at_the_cap_and_flags_overflow() {
        let (mut writer, reader) = tokio::io::duplex(64 * 1024);
        let filler = tokio::spawn(async move {
            let _ = writer.write_all(&vec![b'x'; STREAM_CAP + 1024]).await;
            let _ = writer.shutdown().await;
        });
        let (buf, over) = read_capped(Some(reader)).await.unwrap();
        assert_eq!(buf.len(), STREAM_CAP);
        assert!(over);
        filler.await.unwrap();
    }

    #[test]
    fn strip_sentinel_removes_all_prompts_and_counts_them() {
        let s = "__CONSTRUCT_SUDO_PROMPT_1__";
        let raw = format!("{s}Sorry, try again.\n{s}sudo: 1 incorrect password attempt\n");
        let (clean, n) = strip_sentinel(raw.as_bytes(), s);
        assert_eq!(n, 2);
        assert_eq!(String::from_utf8(clean).unwrap(), "Sorry, try again.\nsudo: 1 incorrect password attempt\n");
    }

    #[test]
    fn distinguishes_auth_failure_from_command_exit_nonzero() {
        // Re-prompted -> auth failure.
        assert!(is_auth_failure(1, 2, b"Sorry, try again.\n"));
        // Single prompt + sudo retry message (e.g. passwd_tries=1) -> auth failure.
        assert!(is_auth_failure(1, 1, b"sudo: 1 incorrect password attempt\n"));
        // Single prompt + ordinary command stderr (e.g. `sudo ls /missing`) -> NOT auth failure.
        assert!(!is_auth_failure(1, 1, b"ls: /missing: No such file or directory\n"));
        // Not in sudoers -> NOT password retry.
        assert!(!is_auth_failure(1, 1, b"alice is not in the sudoers file. This incident will be reported.\n"));
        // Succeeded -> never auth failure.
        assert!(!is_auth_failure(0, 1, b""));
        // NOPASSWD command failed -> no prompt sentinel at all -> NOT auth failure.
        assert!(!is_auth_failure(1, 0, b"command failed\n"));
    }
}
