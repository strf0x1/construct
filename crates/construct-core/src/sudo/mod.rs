//! Host-side `sudo` broker and sandbox shim (#519, ADR 0091).
//!
//! The design choice: every shell call prepends a `sudo`/`sudoedit` symlink
//! (`shim`) on `PATH` talking to a per-call `0600` Unix socket in `$TMPDIR`
//! (`broker`). Only interactive local TUI sessions may authenticate; the host
//! spawns `/usr/bin/sudo -S -k -p <sentinel> [safe-flags] -- <command>` via
//! direct `execve`, writes the password once to a private pipe FD, zeroizes
//! it in RAM, strips the sentinel, retries wrong passwords up to 3 times, and
//! scrubs every attempted password (even `< 8` chars) before bytes return.

mod broker;
mod exec;
pub mod parse;
mod protocol;
pub mod shim;

pub use broker::CallBroker;

use crate::sandbox::Policy;
use std::path::PathBuf;
use zeroize::Zeroizing;

/// Env var carrying the per-call sudo broker Unix socket path into the sandbox.
pub const BROKER_ENV: &str = "CONSTRUCT_SUDO_BROKER";
/// Optional test override pointing at a fake `sudo` binary on the host.
pub const BIN_ENV: &str = "CONSTRUCT_SUDO_BIN";
/// Default host sudo executable spawned via direct `execve`.
pub const DEFAULT_SUDO_BIN: &str = "/usr/bin/sudo";
/// Maximum password authentication attempts per `sudo` invocation.
pub const MAX_ATTEMPTS: u8 = 3;
/// Exact notice displayed on wrong-password retry.
pub const RETRY_NOTICE: &str = "Incorrect password — try again";
const REDACTED_PLACEHOLDER: &str = "[REDACTED:SUDO_PASSWORD]";

/// Resolve the host `sudo` binary outside sandbox-writable roots so the
/// sandboxed agent cannot plant or overwrite a trojan `sudo`.
pub fn host_sudo_bin(policy: &Policy) -> Result<PathBuf, String> {
    if let Ok(raw) = std::env::var(BIN_ENV)
        && !raw.trim().is_empty()
    {
        let p = PathBuf::from(raw.trim());
        if !p.is_file() {
            return Err(format!("construct sudo broker: {BIN_ENV} ({}) is not a file", p.display()));
        }
        let real = p.canonicalize().unwrap_or(p);
        if !policy.off && policy.write.iter().any(|w| real.starts_with(w)) {
            return Err(format!(
                "construct sudo broker: refusing {BIN_ENV} ({}) inside a sandbox-writable directory",
                real.display()
            ));
        }
        return Ok(real);
    }
    let default = PathBuf::from(DEFAULT_SUDO_BIN);
    if default.is_file() {
        return Ok(default);
    }
    Err(format!("construct sudo broker: {DEFAULT_SUDO_BIN} was not found on this host"))
}

/// Transient exact-string redaction for one `sudo` call's output stream.
///
/// Bypasses `guard::vault`'s 8-character floor so even short typed passwords
/// (1–7 chars) are scrubbed if a privileged command echoes them back, then
/// applies standard `guard::Redactor` pattern scrubbing.
pub fn redact(bytes: &[u8], secrets: &[Zeroizing<String>]) -> Vec<u8> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let mut patterns: Vec<Zeroizing<String>> = Vec::new();
    for s in secrets {
        if s.is_empty() {
            continue;
        }
        push_unique(&mut patterns, s.as_str());
        // For passwords >= 4 chars, also scrub base64 and URL-encoded forms.
        if s.len() >= 4 {
            let b64 = crate::base64::encode(s.as_bytes());
            push_unique(&mut patterns, &b64);
            let b64_nopad = b64.trim_end_matches('=');
            if !b64_nopad.is_empty() {
                push_unique(&mut patterns, b64_nopad);
            }
            let url_up = url_encode(s, true);
            if url_up != s.as_str() {
                push_unique(&mut patterns, &url_up);
            }
            let url_lo = url_encode(s, false);
            if url_lo != s.as_str() {
                push_unique(&mut patterns, &url_lo);
            }
        }
    }
    // Longest first so shorter attempted passwords never split longer ones.
    patterns.sort_by_key(|a| std::cmp::Reverse(a.len()));

    let mut text = String::from_utf8_lossy(bytes).into_owned();
    let mut changed = false;
    for pat in &patterns {
        if text.contains(pat.as_str()) {
            text = text.replace(pat.as_str(), REDACTED_PLACEHOLDER);
            changed = true;
        }
    }
    let redactor = crate::guard::Redactor::with_extra(None, Vec::new());
    let cleaned = redactor.redact(&text);
    if !changed && cleaned.count == 0 { bytes.to_vec() } else { cleaned.text.into_bytes() }
}

fn push_unique(out: &mut Vec<Zeroizing<String>>, val: &str) {
    if !val.is_empty() && !out.iter().any(|existing| existing.as_str() == val) {
        out.push(Zeroizing::new(val.to_string()));
    }
}

fn url_encode(input: &str, upper: bool) -> String {
    let hex: &[u8; 16] = if upper { b"0123456789ABCDEF" } else { b"0123456789abcdef" };
    let mut out = String::with_capacity(input.len());
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(hex[(b >> 4) as usize] as char);
            out.push(hex[(b & 0x0f) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_short_passwords_below_eight_char_floor() {
        let short = vec![Zeroizing::new("pw42".into())];
        let b64 = crate::base64::encode(b"pw42");
        let input = format!("echoed pw42 and b64={b64} ok");
        let out = String::from_utf8(redact(input.as_bytes(), &short)).unwrap();
        assert!(!out.contains("pw42"), "{out}");
        assert!(!out.contains(&b64), "{out}");
        assert_eq!(out, "echoed [REDACTED:SUDO_PASSWORD] and b64=[REDACTED:SUDO_PASSWORD] ok");

        let tiny = vec![Zeroizing::new("x9".into())];
        let out2 = String::from_utf8(redact(b"secret=x9 done", &tiny)).unwrap();
        assert_eq!(out2, "secret=[REDACTED:SUDO_PASSWORD] done");
    }

    #[test]
    fn redacts_all_attempted_passwords_longest_first() {
        let secrets = vec![Zeroizing::new("pass".into()), Zeroizing::new("pass123".into())];
        let out = String::from_utf8(redact(b"tried pass and pass123", &secrets)).unwrap();
        assert_eq!(out, "tried [REDACTED:SUDO_PASSWORD] and [REDACTED:SUDO_PASSWORD]");
    }

    #[test]
    fn empty_password_leaves_output_untouched() {
        let secrets = vec![Zeroizing::new(String::new())];
        assert_eq!(redact(b"hello world\n", &secrets), b"hello world\n");
    }
}
