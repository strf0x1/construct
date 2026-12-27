//! `/prompt`: open the system prompt this session sends, and act on its keys.

use super::{App, clip};
use crate::overlays::prompt::{Outcome, PromptView};
use crate::theme;
use crossterm::event::KeyEvent;
use std::time::Instant;

impl App {
    pub(super) fn open_prompt(&mut self) {
        if self.peers.focused().is_some() {
            let why = "a peer builds its prompt on its own machine; run `construct prompt` there";
            self.notify_peer(theme::YELLOW, why.into());
            return;
        }
        match &self.system_prompt {
            Some(p) => self.prompt_view = Some(PromptView::open(p.clone())),
            None => self.notify_peer(theme::DIM, "session not started yet".into()),
        }
    }

    /// Whether the open prompt view took the key.
    pub(super) fn prompt_key(&mut self, k: KeyEvent) -> bool {
        let Some(view) = self.prompt_view.as_mut() else { return false };
        match view.key(k) {
            Outcome::Stay => {}
            Outcome::Close => self.prompt_view = None,
            Outcome::Copy(text) => {
                let msg = if clip::copy(&text) { "copied (truncated)" } else { "copied the system prompt" };
                self.toast = Some((msg.into(), theme::GREEN, Instant::now()));
            }
        }
        true
    }
}
