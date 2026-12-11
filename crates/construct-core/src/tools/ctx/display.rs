//! Who sees the images a tool result carries. The user does when the front
//! end draws them: set once by the TUI when its terminal draws pictures (ADR
//! 0084), off for `run`, ACP and the learner, so a tool never tells the model
//! the user sees what nobody drew. The model does when it takes images: set
//! by the agent from the selected model's `vision` tag, again on every model
//! switch (ADR 0085), so a tool attaches pixels only for a model that reads
//! them.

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

    /// Whether the model is sent an image a result attaches.
    pub fn sees_images(&self) -> bool {
        self.sees_images.load(Ordering::Relaxed)
    }

    pub(crate) fn set_sees_images(&self, on: bool) {
        self.sees_images.store(on, Ordering::Relaxed);
    }
}
