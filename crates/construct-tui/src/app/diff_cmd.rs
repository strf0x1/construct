//! `/diff` and `Alt+D`: open (or toggle) the session diff popout (#74).

use super::{App, clip};
use crate::overlays::diff::{DiffPopout, Outcome as DiffOutcome};
use crate::theme;
use crate::transcript::Item;
use crossterm::event::KeyEvent;
use std::time::Instant;

impl App {
    pub(super) fn open_diff(&mut self) {
        if self.diff_view.is_some() {
            self.diff_view = None;
            return;
        }
        let entries = self.transcript.session_diffs();
        if entries.is_empty() {
            self.transcript.push(Item::Notice(theme::DIM, "no file edits in this session yet".into()));
            return;
        }
        self.diff_view = Some(DiffPopout::open(entries));
    }

    /// Whether the open diff popout took the key.
    pub(super) fn diff_key(&mut self, k: KeyEvent) -> bool {
        let Some(view) = self.diff_view.as_mut() else { return false };
        match view.key(k) {
            DiffOutcome::Stay => {}
            DiffOutcome::Close => self.diff_view = None,
            DiffOutcome::Copy(text) => {
                let msg = if clip::copy(&text) { "copied (truncated)" } else { "copied session diff" };
                self.toast = Some((msg.into(), theme::GREEN, Instant::now()));
            }
        }
        true
    }
}
