//! The one sanctioned way to continue after a poisoned lock.
//!
//! A panic while holding a lock poisons it. For state whose invariant still
//! holds after a panic (a journal connection, a cache, a counter), taking the
//! inner guard and carrying on beats failing every later call. Callers that
//! must not continue use `.lock().unwrap()` with an explicit
//! `#[expect(clippy::unwrap_used, reason = "poisoned lock: …")]`; clippy's
//! `disallowed_methods` rule on `PoisonError::into_inner` makes the choice
//! visible at every lock site.

use std::sync::{Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// Recover a `Mutex` guard after a previous holder panicked.
pub trait MutexRecover<T> {
    fn lock_recover(&self) -> MutexGuard<'_, T>;
}

impl<T> MutexRecover<T> for Mutex<T> {
    #[expect(clippy::disallowed_methods, reason = "the one sanctioned PoisonError::into_inner call")]
    fn lock_recover(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Recover an `RwLock` read or write guard after a previous holder panicked.
pub trait RwLockRecover<T> {
    fn read_recover(&self) -> RwLockReadGuard<'_, T>;
    fn write_recover(&self) -> RwLockWriteGuard<'_, T>;
}

impl<T> RwLockRecover<T> for RwLock<T> {
    #[expect(clippy::disallowed_methods, reason = "the one sanctioned PoisonError::into_inner call")]
    fn read_recover(&self) -> RwLockReadGuard<'_, T> {
        self.read().unwrap_or_else(PoisonError::into_inner)
    }

    #[expect(clippy::disallowed_methods, reason = "the one sanctioned PoisonError::into_inner call")]
    fn write_recover(&self) -> RwLockWriteGuard<'_, T> {
        self.write().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    #[test]
    fn a_panicking_holder_does_not_poison_recovery() {
        let m = Mutex::new(0);
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let mut g = m.lock_recover();
            *g = 7;
            panic!("holder died");
        }));
        assert_eq!(*m.lock_recover(), 7);

        let rw = RwLock::new(0);
        let _ = catch_unwind(AssertUnwindSafe(|| {
            *rw.write_recover() = 9;
            panic!("holder died");
        }));
        assert_eq!(*rw.read_recover(), 9);
    }
}
