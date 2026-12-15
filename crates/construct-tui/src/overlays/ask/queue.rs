//! FIFO queue and key routing for active permission and `sudo` prompts
//! (#519, ADR 0091).
//!
//! The design choice: while a prompt is on screen it captures every key so
//! typing cannot leak into the composer or answer by accident; `Ctrl+C`
//! cancels all queued prompts and the active turn, while `Esc` denies only
//! the front `sudo` dialog without killing the turn.

use super::{Choice, Prompt};
use construct_core::permission::Verdict;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use std::collections::VecDeque;
use zeroize::Zeroize;

/// What a key did to the permission prompt queue.
pub(crate) enum AskOutcome {
    /// No prompt was active.
    Inactive,
    /// Key was handled inside the prompt panel (navigation, scroll, typing, or grace guard).
    Consumed,
    /// User answered the front prompt.
    Answered { text: String, allowed: bool },
    /// User interrupted the turn: every queued prompt was cancelled; caller should cancel the turn.
    Cancelled(Vec<String>),
}

/// Questions waiting for a key, oldest first; the front one is on screen.
#[derive(Default)]
pub(crate) struct PromptQueue {
    prompts: VecDeque<Prompt>,
}

impl PromptQueue {
    pub(crate) fn push(&mut self, prompt: Prompt) {
        self.prompts.push_back(prompt);
    }

    pub(crate) fn clear(&mut self) {
        self.prompts.clear();
    }

    /// Drop questions whose call has gone (interrupted, timed out).
    pub(crate) fn prune(&mut self) {
        self.prompts.retain(|p| !p.stale());
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.prompts.is_empty()
    }

    pub(crate) fn panel_height(&self, width: u16, max: u16) -> Option<u16> {
        self.prompts.front().map(|p| p.height(width, max))
    }

    pub(crate) fn render_front(&self, f: &mut Frame, area: Rect, phase: f32) {
        if let Some(p) = self.prompts.front() {
            p.render(f, area, self.prompts.len() - 1, phase);
        }
    }

    /// A paste while a prompt is up. Only the sudo dialog takes text — the
    /// password — and a password is one line, so control characters (newlines,
    /// tabs, escapes) are stripped; every other prompt ignores the paste
    /// entirely. A paste must never reach the composer: a pasted sudo
    /// password would otherwise sit in plain text in the input line, sendable
    /// to the model (#519).
    pub(crate) fn paste(&mut self, s: &str) {
        self.prune();
        let Some(p) = self.prompts.front_mut() else { return };
        if !p.ready() || !p.is_sudo() {
            return;
        }
        for c in s.chars() {
            if !c.is_control() {
                p.secret_input.push(c);
            }
        }
    }

    /// Handle a key while a permission or sudo prompt may be on screen.
    pub(crate) fn key(&mut self, k: KeyEvent) -> AskOutcome {
        self.prune();
        if self.prompts.is_empty() {
            return AskOutcome::Inactive;
        }
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        // Ctrl+C always interrupts the whole turn and dismisses every queued prompt.
        if ctrl && k.code == KeyCode::Char('c') {
            return self.cancel_all();
        }
        if self.prompts.front().is_some_and(Prompt::is_sudo) {
            return self.sudo_key(k, ctrl, alt);
        }
        // For standard permission prompts, Esc also cancels the turn.
        if k.code == KeyCode::Esc {
            return self.cancel_all();
        }
        let Some(p) = self.prompts.front_mut() else {
            return AskOutcome::Inactive;
        };
        if !p.ready() {
            return AskOutcome::Consumed;
        }
        let choices = p.choices();
        // The choices are a pinned footer moved with left/right (#515); the
        // scroll keys are free for the content, however long it is.
        let pick = match k.code {
            KeyCode::Left | KeyCode::Char('h') => {
                p.selected = (p.selected + choices.len() - 1) % choices.len();
                None
            }
            KeyCode::Right | KeyCode::Char('l') => {
                p.selected = (p.selected + 1) % choices.len();
                None
            }
            KeyCode::Tab => {
                if p.folder_offered().is_some() {
                    p.toggle_folder();
                } else {
                    p.selected = (p.selected + 1) % choices.len();
                }
                None
            }
            KeyCode::BackTab => {
                if p.folder_offered().is_some() {
                    p.toggle_folder();
                } else {
                    p.selected = (p.selected + choices.len() - 1) % choices.len();
                }
                None
            }
            KeyCode::Up | KeyCode::Char('k') => {
                p.scroll = p.scroll.min(p.scroll_limit.get()).saturating_sub(1);
                None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                p.scroll = p.scroll.min(p.scroll_limit.get()).saturating_add(1).min(p.scroll_limit.get());
                None
            }
            KeyCode::PageUp => {
                p.scroll = p.scroll.min(p.scroll_limit.get()).saturating_sub(5);
                None
            }
            KeyCode::PageDown => {
                p.scroll = p.scroll.min(p.scroll_limit.get()).saturating_add(5).min(p.scroll_limit.get());
                None
            }
            KeyCode::Home => {
                p.scroll = 0;
                None
            }
            KeyCode::End => {
                p.scroll = p.scroll_limit.get();
                None
            }
            KeyCode::Enter => choices.get(p.selected).copied(),
            KeyCode::Char(c) if !ctrl => choices.iter().copied().find(|ch| ch.key() == c.to_ascii_lowercase()),
            _ => None,
        };
        if let Some(choice) = pick
            && let Some(mut front) = self.prompts.pop_front()
        {
            let text = front.choose(choice);
            return AskOutcome::Answered { text, allowed: choice != Choice::Deny };
        }
        AskOutcome::Consumed
    }

    fn cancel_all(&mut self) -> AskOutcome {
        let mut texts = Vec::with_capacity(self.prompts.len());
        while let Some(mut p) = self.prompts.pop_front() {
            texts.push(p.answer(Verdict::Cancel));
        }
        AskOutcome::Cancelled(texts)
    }

    fn sudo_key(&mut self, k: KeyEvent, ctrl: bool, alt: bool) -> AskOutcome {
        // Esc denies just this sudo call without cancelling the turn.
        if k.code == KeyCode::Esc {
            if let Some(mut front) = self.prompts.pop_front() {
                let text = front.answer(Verdict::Deny);
                return AskOutcome::Answered { text, allowed: false };
            }
            return AskOutcome::Inactive;
        }
        let Some(p) = self.prompts.front_mut() else {
            return AskOutcome::Inactive;
        };
        if !p.ready() {
            return AskOutcome::Consumed;
        }
        match k.code {
            KeyCode::Up => p.scroll = p.scroll.min(p.scroll_limit.get()).saturating_sub(1),
            KeyCode::Down => p.scroll = p.scroll.min(p.scroll_limit.get()).saturating_add(1).min(p.scroll_limit.get()),
            KeyCode::PageUp => p.scroll = p.scroll.min(p.scroll_limit.get()).saturating_sub(5),
            KeyCode::PageDown => {
                p.scroll = p.scroll.min(p.scroll_limit.get()).saturating_add(5).min(p.scroll_limit.get());
            }
            KeyCode::Home => p.scroll = 0,
            KeyCode::End => p.scroll = p.scroll_limit.get(),
            KeyCode::Backspace => {
                p.secret_input.pop();
            }
            KeyCode::Char('u' | 'w') if ctrl => p.secret_input.zeroize(),
            KeyCode::Enter => {
                if let Some(mut front) = self.prompts.pop_front() {
                    let text = front.submit_secret();
                    return AskOutcome::Answered { text, allowed: true };
                }
            }
            KeyCode::Char(c) if !ctrl && !alt => p.secret_input.push(c),
            _ => {}
        }
        AskOutcome::Consumed
    }
}
