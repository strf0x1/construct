//! Host-side direct `execve` of `/usr/bin/sudo` for one authentication attempt
//! (#519, ADR 0091).
//!
//! The design choice: spawn `/usr/bin/sudo` directly via
//! `tokio::process::Command::new` (never a shell wrapper), pass `-S -k -p
//! <internal-sentinel> [safe-flags] -- <command>`, write `password + "\n"` to
//! the private stdin pipe, close stdin immediately, zeroize the buffer, strip
//! `<internal-sentinel>` from stderr, and distinguish wrong-password auth
//! failure from an ordinary non-zero command exit code.

use super::parse::Parsed;
use super::protocol::Response;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;
use zeroize::Zeroizing;

static NEXT_SENTINEL: AtomicU64 = AtomicU64::new(1);

/// Result of one host `/usr/bin/sudo` attempt.
pub(super) enum Attempt {
    /// Sudo rejected the password and wants another try.
    AuthFailed,
    /// The command ran (or sudo failed for a non-password reason such as not
    /// in sudoers, spawn error, or cancellation).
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

    let out = tokio::select! {
        res = child.wait_with_output() => res,
        Ok(_) = cancel.wait_for(|c| *c) => {
            return Attempt::Finished(Response::error("construct sudo broker: cancelled"));
        }
    };

    let output = match out {
        Ok(o) => o,
        Err(e) => {
            return Attempt::Finished(Response::error(format!(
                "construct sudo broker: wait {}: {e}",
                sudo_bin.display()
            )));
        }
    };

    let exit = output.status.code().unwrap_or(1);
    let (stderr, sentinel_count) = strip_sentinel(&output.stderr, &sentinel);
    if is_auth_failure(exit, sentinel_count, &stderr) {
        return Attempt::AuthFailed;
    }

    Attempt::Finished(Response { stdout: output.stdout, stderr, exit })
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
