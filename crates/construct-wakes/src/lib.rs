//! `file` and `log` wake sources (#419, ADR 0079): a trigger that wakes a
//! headless construct when files change, or when lines matching a pattern
//! are written to a log. An optional crate: the binary registers
//! [`FileSource`] and [`LogSource`] in `cli/sources.rs` when its `wakes`
//! feature is on (in `full`, not `lean` or bare).
//!
//! The design choice: both poll (`every`, default one second) instead of
//! subscribing to OS file events. A poll needs no dependency, sees a
//! rotation or a truncation directly in the file's inode and size, and
//! works the same on network and container filesystems, where OS events
//! often never arrive. Each source folds a burst into one event (`debounce`)
//! with counts and a bounded sample (`fold.rs`); the `WakeBus` then applies
//! `coalesce`, `cooldown` and the `<wake>` fence as for every source.

mod file;
mod fold;
mod log;
mod paths;
mod tail;
mod trigger;

pub use file::FileSource;
pub use log::LogSource;
