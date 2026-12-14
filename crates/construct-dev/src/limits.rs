//! Timing limits for e2e tests and drive scripts.
//!
//! One definition of "slow runner": every smoke limit goes through `slow`, so
//! `CONSTRUCT_E2E_SLOW=1` (set in CI) scales them all the same way.

/// A timing limit in ms, doubled under `CONSTRUCT_E2E_SLOW=1`. These are smoke
/// limits that catch a hang; real timings are the bench's job. The e2e tests'
/// `budget` and the drive script's `wait`/`gone`/`settle` timeouts call it.
pub fn slow(ms: u64) -> u64 {
    if std::env::var_os("CONSTRUCT_E2E_SLOW").is_some_and(|v| v == "1") { ms * 2 } else { ms }
}
