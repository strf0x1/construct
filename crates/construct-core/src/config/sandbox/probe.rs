//! Whether this machine can sandbox shell commands at all, asked once per
//! process, and what construct says when it can't (ADR 0086).
//!
//! The design choice a reader must know: the answer is a fact about the
//! kernel, like the RAM `memory_max` is a share of, so it lives with the
//! config that depends on it, where the UI may read it too. It is probed once
//! (a single syscall, cheap enough for the first frame) and never cached on
//! disk. `[sandbox] fallback` decides what a missing sandbox means.

use super::Fallback;
use std::sync::OnceLock;

/// Set to `missing` to make this process behave as if the machine had no
/// sandbox: how tests and a curious user reach the fallback on a machine
/// that has one. It can't turn a sandbox off by itself; `fallback` decides.
pub const PROBE_ENV: &str = "CONSTRUCT_SANDBOX_PROBE";

/// Why this machine can't sandbox shell commands, or `None` when it can.
pub fn missing() -> Option<&'static str> {
    static PROBED: OnceLock<Option<&'static str>> = OnceLock::new();
    *PROBED.get_or_init(|| {
        if std::env::var(PROBE_ENV).is_ok_and(|v| v == "missing") {
            return Some("This computer has no sandbox (CONSTRUCT_SANDBOX_PROBE=missing)");
        }
        probe()
    })
}

/// The one-line warning shown to the user (stderr) for a fallback in force.
pub fn warning(fallback: Fallback) -> String {
    let why = missing().unwrap_or_else(platform_why);
    match fallback {
        Fallback::Off => format!(
            "{why}, so the sandbox is off: shell commands run with your own permissions, including the network and construct's own keys."
        ),
        Fallback::Ask => {
            format!("{why}, so shell commands can't be sandboxed. The first one asks whether to run them without it.")
        }
        Fallback::Refuse => {
            format!("{why}, so shell commands can't be sandboxed and won't run ([sandbox] fallback = \"refuse\").")
        }
    }
}

#[cfg(target_os = "linux")]
fn platform_why() -> &'static str {
    "This computer's kernel has no Landlock"
}

#[cfg(not(target_os = "linux"))]
fn platform_why() -> &'static str {
    "construct has no sandbox for this operating system"
}

/// Ask the kernel for its Landlock ABI version, the way the `landlock` crate
/// does before building a ruleset: a positive version means it is enforced.
#[cfg(target_os = "linux")]
fn probe() -> Option<&'static str> {
    const LANDLOCK_CREATE_RULESET_VERSION: libc::c_uint = 1;
    // SAFETY: with a null attribute pointer and size 0, this flag only asks
    // for the ABI version; nothing is created or restricted.
    let v = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<u8>(),
            0usize,
            LANDLOCK_CREATE_RULESET_VERSION,
        )
    };
    (v < 1).then(platform_why)
}

/// Seatbelt is part of every macOS (ADR 0028).
#[cfg(target_os = "macos")]
fn probe() -> Option<&'static str> {
    None
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn probe() -> Option<&'static str> {
    Some(platform_why())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_fallback_names_the_reason_and_its_consequence() {
        assert!(warning(Fallback::Off).contains("the sandbox is off"));
        assert!(warning(Fallback::Ask).contains("asks"));
        assert!(warning(Fallback::Refuse).contains("won't run"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_always_has_seatbelt() {
        assert_eq!(probe(), None);
    }
}
