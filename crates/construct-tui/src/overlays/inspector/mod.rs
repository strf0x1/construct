//! The Tool Inspector overlay (`Ctrl+O`): browse every tool call (and
//! optionally reasoning block) in the current turn or whole session without
//! exploding the transcript inline. Supports vim-style `/` filtering, wave
//! jumping, error filtering, independent output scrolling, OSC 52 copy, and
//! `Enter` to pin/unpin a single call open in the main transcript.

mod draw;
mod preview;
mod types;

pub(crate) use types::{Child, Item, Kind, Outcome, Status};
use types::{Pane, Scope};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::TableState;

pub(crate) struct Inspector {
    items: Vec<Item>,
    active_turn: usize,
    scope: Scope,
    focus: Pane,
    errors_only: bool,
    show_reasoning: bool,
    show_args: bool,
    searching: bool,
    query: String,
    shown: Vec<usize>,
    selected: usize,
    table: TableState,
    output_scroll: u16,
    last_max_scroll: u16,
}

impl Inspector {
    /// Open the inspector over `items`, focused on `initial` (index into `items`).
    pub(crate) fn open(items: Vec<Item>, current_turn: usize, initial: usize) -> Self {
        let active_turn = items.get(initial).map_or(current_turn.max(1), |it| it.turn);
        let has_tools = items.iter().any(|it| !it.is_reasoning());
        let initial_block = items.get(initial).map(|it| it.block_idx);
        let mut ins = Self {
            items,
            active_turn,
            scope: Scope::Turn,
            focus: Pane::List,
            errors_only: false,
            show_reasoning: !has_tools,
            show_args: false,
            searching: false,
            query: String::new(),
            shown: Vec::new(),
            selected: 0,
            table: TableState::default(),
            output_scroll: 0,
            last_max_scroll: 0,
        };
        ins.refilter(initial_block);
        // If current turn has nothing (e.g. prose-only turn), fall back to full session.
        if ins.shown.is_empty() && !ins.items.is_empty() {
            ins.scope = Scope::Session;
            ins.refilter(initial_block);
        }
        ins
    }

    pub(crate) fn paste(&mut self, s: &str) {
        if self.searching {
            self.query.push_str(&s.replace(['\r', '\n'], " "));
            self.refilter(None);
        }
    }

    fn current(&self) -> Option<&Item> {
        self.shown.get(self.selected).and_then(|&i| self.items.get(i))
    }

    fn refilter(&mut self, keep_block: Option<usize>) {
        let keep = keep_block.or_else(|| self.current().map(|it| it.block_idx));
        let needle = self.query.trim().to_lowercase();
        self.shown = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, it)| self.scope == Scope::Session || it.turn == self.active_turn)
            .filter(|(_, it)| self.show_reasoning || !it.is_reasoning())
            .filter(|(_, it)| !self.errors_only || matches!(it.status, Status::Err | Status::Exit(_)))
            .filter(|(_, it)| it.matches(&needle))
            .map(|(i, _)| i)
            .collect();
        self.selected = keep
            .and_then(|b| self.shown.iter().position(|&i| self.items[i].block_idx == b))
            .unwrap_or_else(|| self.shown.len().saturating_sub(1));
        self.output_scroll = 0;
        self.table = TableState::default();
    }

    fn step_list(&mut self, by: isize) {
        let n = self.shown.len();
        if n > 0 {
            self.selected = (self.selected as isize + by).rem_euclid(n as isize) as usize;
            self.output_scroll = 0;
        }
    }

    fn jump_wave(&mut self, forward: bool) {
        if self.shown.is_empty() {
            return;
        }
        let mut starts: Vec<usize> = Vec::new();
        let mut prev_wave = None;
        for (pos, &idx) in self.shown.iter().enumerate() {
            let w = self.items[idx].wave;
            if prev_wave != Some(w) {
                starts.push(pos);
                prev_wave = Some(w);
            }
        }
        if starts.len() <= 1 {
            return;
        }
        let cur_wave = self.items[self.shown[self.selected]].wave;
        let cur_group = starts.iter().position(|&p| self.items[self.shown[p]].wave == cur_wave).unwrap_or(0);
        let next =
            if forward { (cur_group + 1) % starts.len() } else { cur_group.checked_sub(1).unwrap_or(starts.len() - 1) };
        self.selected = starts[next];
        self.output_scroll = 0;
    }

    fn scroll_output(&mut self, delta: i32) {
        let next = i32::from(self.output_scroll).saturating_add(delta).clamp(0, i32::from(self.last_max_scroll));
        self.output_scroll = next as u16;
    }

    fn copy_payload(&self) -> Option<String> {
        let item = self.current()?;
        if self.show_args {
            Some(item.pretty_args())
        } else if !item.output.is_empty() {
            Some(item.output.clone())
        } else {
            Some(format!("{} {}", item.title(), item.detail()))
        }
    }

    pub(crate) fn key(&mut self, k: KeyEvent) -> Outcome {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        if self.searching {
            return self.search_key(k, ctrl, alt);
        }
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') if !ctrl && !alt => return Outcome::Close,
            KeyCode::Char('o' | 'c' | 'd') if ctrl => return Outcome::Close,
            KeyCode::Char('/') if !ctrl && !alt => self.searching = true,
            KeyCode::Backspace if !self.query.is_empty() => {
                self.query.clear();
                self.refilter(None);
            }
            KeyCode::Tab => {
                self.focus = match self.focus {
                    Pane::List => Pane::Output,
                    Pane::Output => Pane::List,
                };
            }
            KeyCode::Enter => {
                return match self.current() {
                    Some(it) => Outcome::Pin(it.block_idx),
                    None => Outcome::Close,
                };
            }
            KeyCode::Char('y') if !ctrl && !alt => {
                if let Some(text) = self.copy_payload() {
                    return Outcome::Copy(text);
                }
            }
            KeyCode::Char('e') if !ctrl && !alt => {
                self.errors_only = !self.errors_only;
                self.refilter(None);
            }
            KeyCode::Char('s') if !ctrl && !alt => {
                self.scope = match self.scope {
                    Scope::Turn => Scope::Session,
                    Scope::Session => Scope::Turn,
                };
                self.refilter(None);
            }
            KeyCode::Char('r') if !ctrl && !alt => {
                self.show_reasoning = !self.show_reasoning;
                self.refilter(None);
            }
            KeyCode::Char('i') if !ctrl && !alt => {
                self.show_args = !self.show_args;
                self.output_scroll = 0;
            }
            KeyCode::Left | KeyCode::Char('[') if !ctrl && !alt => self.jump_wave(false),
            KeyCode::Right | KeyCode::Char(']') if !ctrl && !alt => self.jump_wave(true),
            KeyCode::Up if alt => self.scroll_output(-3),
            KeyCode::Down if alt => self.scroll_output(3),
            KeyCode::PageUp if alt => self.scroll_output(-10),
            KeyCode::PageDown if alt => self.scroll_output(10),
            KeyCode::Up | KeyCode::Char('k') if !ctrl && !alt => match self.focus {
                Pane::List => self.step_list(-1),
                Pane::Output => self.scroll_output(-1),
            },
            KeyCode::Down | KeyCode::Char('j') if !ctrl && !alt => match self.focus {
                Pane::List => self.step_list(1),
                Pane::Output => self.scroll_output(1),
            },
            KeyCode::Char('p') if ctrl => self.step_list(-1),
            KeyCode::Char('n') if ctrl => self.step_list(1),
            KeyCode::PageUp => match self.focus {
                Pane::List => self.step_list(-8),
                Pane::Output => self.scroll_output(-10),
            },
            KeyCode::PageDown => match self.focus {
                Pane::List => self.step_list(8),
                Pane::Output => self.scroll_output(10),
            },
            KeyCode::Home | KeyCode::Char('g') if !ctrl && !alt => match self.focus {
                Pane::List => {
                    self.selected = 0;
                    self.output_scroll = 0;
                }
                Pane::Output => self.output_scroll = 0,
            },
            KeyCode::End | KeyCode::Char('G') if !ctrl && !alt => match self.focus {
                Pane::List => {
                    self.selected = self.shown.len().saturating_sub(1);
                    self.output_scroll = 0;
                }
                Pane::Output => self.output_scroll = self.last_max_scroll,
            },
            _ => {}
        }
        Outcome::Stay
    }

    fn search_key(&mut self, k: KeyEvent, ctrl: bool, alt: bool) -> Outcome {
        match k.code {
            KeyCode::Char('c' | 'd') if ctrl => return Outcome::Close,
            KeyCode::Esc => {
                self.query.clear();
                self.searching = false;
                self.refilter(None);
            }
            KeyCode::Enter => self.searching = false,
            KeyCode::Backspace => {
                self.query.pop();
                self.refilter(None);
            }
            KeyCode::Char('u') if ctrl => {
                self.query.clear();
                self.refilter(None);
            }
            KeyCode::Char(c) if !ctrl && !alt => {
                self.query.push(c);
                self.refilter(None);
            }
            _ => {}
        }
        Outcome::Stay
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use construct_core::tools::OutputKind;

    fn item(block_idx: usize, turn: usize, wave: usize, name: &str, status: Status, out: &str) -> Item {
        Item {
            block_idx,
            turn,
            wave,
            kind: Kind::Tool {
                name: name.into(),
                detail: format!("{name}-arg"),
                args: format!(r#"{{"arg":"{name}"}}"#),
                out: OutputKind::Plain,
                diff: None,
                children: vec![],
            },
            status,
            ms: 10,
            output: out.into(),
            pinned: false,
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn vim_search_filters_and_escapes_cleanly() {
        let items = vec![
            item(1, 1, 1, "read", Status::Ok, "alpha"),
            item(2, 1, 1, "bash", Status::Err, "boom"),
            item(3, 1, 2, "grep", Status::Ok, "gamma"),
        ];
        let mut ins = Inspector::open(items, 1, 2);
        assert_eq!(ins.shown.len(), 3);
        ins.key(key(KeyCode::Char('/')));
        for c in "boom".chars() {
            ins.key(key(KeyCode::Char(c)));
        }
        assert_eq!(ins.shown.len(), 1);
        assert_eq!(ins.current().unwrap().title(), "bash");
        ins.key(key(KeyCode::Enter));
        assert!(!ins.searching);
        assert_eq!(ins.key(key(KeyCode::Enter)), Outcome::Pin(2));
    }

    #[test]
    fn wave_jump_and_errors_and_scope_toggles_work() {
        let items = vec![
            item(1, 1, 1, "read", Status::Ok, "t1"),
            item(2, 2, 2, "read", Status::Ok, "t2a"),
            item(3, 2, 2, "grep", Status::Ok, "t2b"),
            item(4, 2, 3, "bash", Status::Err, "fail"),
        ];
        let mut ins = Inspector::open(items, 2, 3);
        assert_eq!(ins.shown.len(), 3);
        ins.key(key(KeyCode::Char('[')));
        assert_eq!(ins.current().unwrap().block_idx, 2);
        ins.key(key(KeyCode::Char('e')));
        assert_eq!(ins.shown.len(), 1);
        assert_eq!(ins.current().unwrap().block_idx, 4);
        ins.key(key(KeyCode::Char('e')));
        ins.key(key(KeyCode::Char('s')));
        assert_eq!(ins.shown.len(), 4);
        assert_eq!(ins.key(key(KeyCode::Char('y'))), Outcome::Copy("fail".into()));
    }
}
