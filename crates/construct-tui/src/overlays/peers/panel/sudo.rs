//! Key and paste handling for a peer's masked `sudo` prompt, kept apart from
//! the join/question popup logic.

use super::super::types::PeerRow;
use super::{Item, Popup, PopupKey};
use crate::theme;
use construct_core::permission::SecretReply;
use crossterm::event::{KeyCode, KeyEvent};
use zeroize::Zeroize;

impl Popup {
    /// A key for a peer's masked `sudo` prompt: Esc/Ctrl+C denies, Enter
    /// submits the password, the rest edits/scrolls without leaving the popup.
    pub(super) fn sudo_key(&mut self, item: &Item, k: KeyEvent, ctrl: bool, alt: bool) -> PopupKey {
        if !self.shown.as_ref().is_some_and(|s| s.1.elapsed() >= theme::GRACE) {
            return PopupKey::Consumed;
        }
        match k.code {
            KeyCode::Esc => self.send_secret(item, SecretReply::Denied),
            KeyCode::Char('c') if ctrl => self.send_secret(item, SecretReply::Cancelled),
            KeyCode::Up => {
                self.scroll = self.scroll.min(self.scroll_limit.get()).saturating_sub(1);
                PopupKey::Consumed
            }
            KeyCode::Down => {
                self.scroll = self.scroll.min(self.scroll_limit.get()).saturating_add(1).min(self.scroll_limit.get());
                PopupKey::Consumed
            }
            KeyCode::PageUp => {
                self.scroll = self.scroll.min(self.scroll_limit.get()).saturating_sub(5);
                PopupKey::Consumed
            }
            KeyCode::PageDown => {
                self.scroll = self.scroll.min(self.scroll_limit.get()).saturating_add(5).min(self.scroll_limit.get());
                PopupKey::Consumed
            }
            KeyCode::Home => {
                self.scroll = 0;
                PopupKey::Consumed
            }
            KeyCode::End => {
                self.scroll = self.scroll_limit.get();
                PopupKey::Consumed
            }
            KeyCode::Backspace => {
                self.secret_input.pop();
                PopupKey::Consumed
            }
            KeyCode::Char('u' | 'w') if ctrl => {
                self.secret_input.zeroize();
                PopupKey::Consumed
            }
            KeyCode::Enter => {
                let secret = std::mem::take(&mut self.secret_input);
                self.send_secret(item, SecretReply::Secret(secret))
            }
            KeyCode::Char(c) if !ctrl && !alt => {
                self.secret_input.push(c);
                PopupKey::Consumed
            }
            _ => PopupKey::Consumed,
        }
    }

    fn send_secret(&mut self, item: &Item, input: SecretReply) -> PopupKey {
        self.set_aside.insert(item.key());
        if let Item::Sudo(p) = item
            && let Some(s) = &p.sudo
        {
            return PopupKey::SendSecret { id: p.id.clone(), request: s.request, input };
        }
        PopupKey::Consumed
    }

    /// A paste while the popup is up: a sudo dialog takes one-line text into
    /// its masked buffer; every other item swallows the paste so it cannot
    /// reach the composer.
    pub(crate) fn paste(&mut self, rows: &[PeerRow], s: &str) -> bool {
        let Some(item) = self.current(rows) else { return false };
        if let Item::Sudo(_) = &item
            && self.shown.as_ref().is_some_and(|shown| shown.1.elapsed() >= theme::GRACE)
        {
            for c in s.chars() {
                if !c.is_control() {
                    self.secret_input.push(c);
                }
            }
        }
        true
    }
}
