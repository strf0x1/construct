//! Tools that change while a session runs (operator tool scripts, #417): a
//! source a crate above core hands the catalog, asked again at each turn's
//! start.
//!
//! The design choice: the set changes only at a turn boundary, and only when
//! what backs it changed. A turn always runs against the tools it started
//! with, a call in flight finishes on the version it began, and an unchanged
//! set leaves the request's tool list, and so the prompt cache, alone.

use super::Tool;
use std::sync::Arc;

/// Something the catalog asks for its current tools at each turn's start.
pub trait LiveTools: Send + Sync {
    /// Re-read what backs the tools. `tools` is the whole current set when it
    /// changed since the last call (`None`: keep what the catalog has).
    fn refresh(&self) -> Refreshed;
}

/// What one `refresh` found.
#[derive(Default)]
pub struct Refreshed {
    pub tools: Option<Vec<Arc<dyn Tool>>>,
    /// Conditions the session journals as `Event::Note` (a script that
    /// failed to load).
    pub notes: Vec<Note>,
}

/// One `Event::Note` a live source hands the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub class: String,
    pub kind: String,
    pub detail: String,
}
