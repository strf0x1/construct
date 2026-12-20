//! Composer side of attachments and history: insert a numbered block for a
//! large paste or clipboard image, move over it as one unit, prune deleted
//! attachments, expand them with their numbers when submitting, and restore
//! history with its chips.

use super::{Composer, History, Submitted};
use crate::pastes::{self, Attachment};

impl Composer {
    /// Replace history after a session restore. On the first session, anything
    /// typed before initialization finished is preserved and appended.
    pub(crate) fn replace_history(&mut self, restored: Vec<String>, keep_draft: bool) {
        let mut entries: Vec<History> =
            restored.into_iter().map(|display| History { display, attachments: Vec::new() }).collect();
        if keep_draft {
            entries.extend(std::mem::take(&mut self.history));
            self.history = entries;
        } else {
            self.input.clear();
            self.cursor = 0;
            self.attachments.clear();
            self.history = entries;
            self.hist_pos = None;
            self.follow_input();
            self.view_top = 0;
        }
        self.palette = None;
    }

    fn push_attachment(&mut self, attachment: Attachment) {
        let id = attachment.id();
        self.attachments.push(attachment);
        let token = pastes::token(id);
        self.input.insert_str(self.cursor, &token);
        self.cursor += token.len();
        self.follow_input();
    }

    fn next_id(&mut self) -> usize {
        self.next_attach += 1;
        self.next_attach
    }

    /// A bracketed paste: large text becomes a numbered block, small text goes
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
        let id = self.next_id();
        self.push_attachment(Attachment::Text { id, text: s });
    }

    /// Attach a clipboard image as a numbered block at the cursor (issue #490).
    pub(crate) fn attach_image(&mut self, mime: String, bytes: Vec<u8>) {
        let id = self.next_id();
        self.push_attachment(Attachment::Image { id, mime, bytes });
    }

    /// Drop attachments whose chip is no longer in the input.
    pub(super) fn prune_attachments(&mut self) {
        let input = &self.input;
        self.attachments.retain(|b| input.contains(&pastes::token(b.id())));
    }

    pub(super) fn token_before_cursor(&self) -> Option<pastes::Token> {
        pastes::ending_at(&self.input, self.cursor)
    }

    pub(super) fn token_after_cursor(&self) -> Option<pastes::Token> {
        pastes::at(&self.input, self.cursor)
    }

    /// Take the draft; history keeps its chips, the model gets numbered full
    /// content in prompt order.
    pub(super) fn submit(&mut self) -> Option<Submitted> {
        let display = self.input.trim().to_string();
        if display.is_empty() {
            return None;
        }
        let expanded = pastes::expand(&display, &self.attachments);
        self.history.push(History { display: display.clone(), attachments: self.attachments.clone() });
        self.hist_pos = None;
        self.input.clear();
        self.cursor = 0;
        self.attachments.clear();
        Some(Submitted { display, text: expanded.text, images: expanded.images })
    }

    /// Recall history entry `i`, or clear the composer for `None`.
    pub(super) fn recall(&mut self, i: Option<usize>) {
        self.input.clear();
        self.cursor = 0;
        self.attachments.clear();
        if let Some(entry) = i.and_then(|i| self.history.get(i)).cloned() {
            self.next_attach = self.next_attach.max(entry.attachments.iter().map(Attachment::id).max().unwrap_or(0));
            self.input = entry.display;
            self.attachments = entry.attachments;
            self.cursor = self.input.len();
        }
        self.hist_pos = i;
        self.follow_input();
    }
}
