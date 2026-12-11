//! What the front end shows beside a tool result: whether it draws the
//! images a result names. Set once by the front end (the TUI when its
//! terminal draws pictures, ADR 0084); off for `run`, ACP and the learner,
//! so a tool never tells the model the user sees what nobody drew.

use super::Ctx;
use std::sync::atomic::Ordering;

impl Ctx {
    /// Whether the user sees an image a result names.
    pub fn shows_images(&self) -> bool {
        self.shows_images.load(Ordering::Relaxed)
    }

    pub(crate) fn set_shows_images(&self, on: bool) {
        self.shows_images.store(on, Ordering::Relaxed);
    }
}
