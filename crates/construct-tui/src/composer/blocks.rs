//! Composer side of large pastes and history: insert a chip for a large
//! paste, move over it as one unit, prune deleted blocks, expand it when
//! submitting, and restore history with its chips.

use super::{Composer, History, Submitted};
use crate::pastes::{self, Block};

impl Composer {
    /// Replace history after a session restore. On the first session, anything
    /// typed before initialization finished is preserved and appended.
    pub(crate) fn replace_history(&mut self, restored: Vec<String>, keep_draft: bool) {
        let mut entries: Vec<History> =
            restored.into_iter().map(|display| History { display, blocks: Vec::new() }).collect();
        if keep_draft {
            entries.extend(std::mem::take(&mut self.history));
            self.history = entries;
        } else {
            self.input.clear();
            self.cursor = 0;
            self.blocks.clear();
            self.history = entries;
            self.hist_pos = None;
            self.follow_input();
            self.view_top = 0;
        }
        self.palette = None;
    }

    /// A bracketed paste: large text becomes a numbered chip, small text goes
    /// in literally as before.
    pub(crate) fn paste(&mut self, s: &str) {
        let s = s.replace("\r\n", "\n").replace('\r', "\n");
        if s.is_empty() {
            return;
        }
        if !pastes::should_compact(&s) {
            self.insert(&s);
            return;
        }
        self.next_paste += 1;
        let id = self.next_paste;
        self.blocks.push(Block { id, text: s });
        let token = pastes::token(id);
        self.input.insert_str(self.cursor, &token);
        self.cursor += token.len();
        self.follow_input();
    }

    /// Drop blocks whose chip is no longer in the input.
    pub(super) fn prune_pastes(&mut self) {
        let input = &self.input;
        self.blocks.retain(|b| input.contains(&pastes::token(b.id)));
    }

    pub(super) fn token_before_cursor(&self) -> Option<pastes::Token> {
        pastes::ending_at(&self.input, self.cursor)
    }

    pub(super) fn token_after_cursor(&self) -> Option<pastes::Token> {
        pastes::at(&self.input, self.cursor)
    }

    /// Take the draft; history keeps its chips, the model gets the full text.
    pub(super) fn submit(&mut self) -> Option<Submitted> {
        let display = self.input.trim().to_string();
        if display.is_empty() {
            return None;
        }
        let text = pastes::expand(&display, &self.blocks);
        self.history.push(History { display: display.clone(), blocks: self.blocks.clone() });
        self.hist_pos = None;
        self.input.clear();
        self.cursor = 0;
        self.blocks.clear();
        Some(Submitted { display, text })
    }

    /// Recall history entry `i`, or clear the composer for `None`.
    pub(super) fn recall(&mut self, i: Option<usize>) {
        self.input.clear();
        self.cursor = 0;
        self.blocks.clear();
        if let Some(entry) = i.and_then(|i| self.history.get(i)).cloned() {
            self.next_paste = self.next_paste.max(entry.blocks.iter().map(|b| b.id).max().unwrap_or(0));
            self.input = entry.display;
            self.blocks = entry.blocks;
            self.cursor = self.input.len();
        }
        self.hist_pos = i;
        self.follow_input();
    }
}
