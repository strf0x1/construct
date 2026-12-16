//! The files overlay (`/files`): a fuzzy-filtered picker of files created or
//! edited this session, and a read-only viewer for the selected one. `ctrl-e`
//! hands the file to the user's external editor from either screen.

mod draw;
pub(crate) mod editor;
pub(crate) mod list;
mod read;
mod viewer;

use crate::text;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use list::{FileEntry, FileList};
use ratatui::widgets::TableState;
use std::path::PathBuf;
pub(crate) use viewer::Viewer;

#[derive(Debug, PartialEq)]
pub(crate) enum Outcome {
    Stay,
    Close,
    Edit(PathBuf),
}

pub(crate) struct Files {
    pub(super) entries: Vec<FileEntry>,
    pub(super) query: String,
    pub(super) shown: Vec<usize>,
    pub(super) selected: usize,
    pub(super) table: TableState,
    pub(super) view: Option<Viewer>,
}

impl Files {
    pub(crate) fn open(entries: Vec<FileEntry>) -> Self {
        let mut f = Self {
            entries,
            query: String::new(),
            shown: Vec::new(),
            selected: 0,
            table: TableState::default(),
            view: None,
        };
        f.refilter();
        f
    }

    pub(crate) fn current(&self) -> Option<&FileEntry> {
        self.shown.get(self.selected).and_then(|&i| self.entries.get(i))
    }

    fn refilter(&mut self) {
        let q = self.query.to_lowercase();
        let mut hits: Vec<((u8, usize), usize)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(n, e)| text::score(&q, &e.display.to_lowercase(), e.op.label()).map(|s| (s, n)))
            .collect();
        hits.sort();
        self.shown = hits.into_iter().map(|(_, n)| n).collect();
        self.selected = 0;
        self.table = TableState::default();
    }

    fn step(&mut self, by: isize) {
        let n = self.shown.len();
        if n > 0 {
            self.selected = (self.selected as isize + by).rem_euclid(n as isize) as usize;
        }
    }

    pub(crate) fn paste(&mut self, s: &str) {
        if self.view.is_none() {
            self.query.push_str(&s.replace(['\r', '\n'], " "));
            self.refilter();
        }
    }

    /// The external editor returned: re-read the open file if there is one.
    pub(crate) fn refresh_view(&mut self) {
        if let Some(v) = self.view.as_mut() {
            v.reload();
        }
    }

    pub(crate) fn key(&mut self, k: KeyEvent) -> Outcome {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        if let Some(v) = self.view.as_mut() {
            match k.code {
                KeyCode::Char('c' | 'd') if ctrl => return Outcome::Close,
                KeyCode::Esc | KeyCode::Char('q') if !ctrl && !alt => {
                    self.view = None;
                }
                KeyCode::Char('e') if ctrl => return Outcome::Edit(v.path.clone()),
                KeyCode::Up | KeyCode::Char('k') if !ctrl && !alt => v.scroll(-1),
                KeyCode::Down | KeyCode::Char('j') if !ctrl && !alt => v.scroll(1),
                KeyCode::PageUp => v.scroll(-10),
                KeyCode::PageDown => v.scroll(10),
                KeyCode::Home | KeyCode::Char('g') if !ctrl && !alt => v.top(),
                KeyCode::End | KeyCode::Char('G') if !ctrl && !alt => v.bottom(),
                _ => {}
            }
            return Outcome::Stay;
        }
        match k.code {
            KeyCode::Esc => return Outcome::Close,
            KeyCode::Char('c' | 'd') if ctrl => return Outcome::Close,
            KeyCode::Enter => {
                if let Some(e) = self.current().cloned() {
                    self.view = Some(Viewer::open(e));
                }
            }
            KeyCode::Char('e') if ctrl => {
                if let Some(e) = self.current() {
                    return Outcome::Edit(e.path.clone());
                }
            }
            KeyCode::Up | KeyCode::Char('p') if k.code == KeyCode::Up || ctrl => self.step(-1),
            KeyCode::Down | KeyCode::Char('n') if k.code == KeyCode::Down || ctrl => self.step(1),
            KeyCode::PageUp => self.step(-8),
            KeyCode::PageDown => self.step(8),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = self.shown.len().saturating_sub(1),
            KeyCode::Backspace => {
                self.query.pop();
                self.refilter();
            }
            KeyCode::Char('u') if ctrl => {
                self.query.clear();
                self.refilter();
            }
            KeyCode::Char(c) if !ctrl && !alt => {
                self.query.push(c);
                self.refilter();
            }
            _ => {}
        }
        Outcome::Stay
    }
}

/// Build the overlay from the session's observed files.
pub(crate) fn open(list: &FileList) -> Files {
    Files::open(list.entries().to_vec())
}

#[cfg(test)]
mod tests {
    use super::list::Op;
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn entry(name: &str) -> FileEntry {
        FileEntry { path: PathBuf::from("/work").join(name), display: name.into(), op: Op::Edited }
    }

    #[test]
    fn picker_filters_selects_and_opens_viewer_while_ctrl_e_edits() {
        let mut f = Files::open(vec![entry("src/main.rs"), entry("docs/readme.md"), entry("Cargo.toml")]);
        f.key(key(KeyCode::Char('m')));
        f.key(key(KeyCode::Char('d')));
        assert_eq!(f.shown.len(), 1);
        assert_eq!(f.current().unwrap().display, "docs/readme.md");
        let ctrl_e = KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL);
        assert_eq!(f.key(ctrl_e), Outcome::Edit(PathBuf::from("/work/docs/readme.md")));
        assert_eq!(f.key(key(KeyCode::Enter)), Outcome::Stay);
        assert!(f.view.is_some());
        assert_eq!(f.key(key(KeyCode::Esc)), Outcome::Stay);
        assert!(f.view.is_none(), "esc returns to the picker");
        assert_eq!(f.key(key(KeyCode::Esc)), Outcome::Close);
    }

    #[test]
    fn buttons_wrap_and_empty_list_does_nothing_on_enter() {
        let mut empty = Files::open(vec![]);
        assert_eq!(empty.key(key(KeyCode::Enter)), Outcome::Stay);
        let mut f = Files::open(vec![entry("a.rs"), entry("b.rs")]);
        f.key(key(KeyCode::Up));
        assert_eq!(f.current().unwrap().display, "b.rs");
        f.key(key(KeyCode::Down));
        assert_eq!(f.current().unwrap().display, "a.rs");
        let ctrl_e = KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL);
        let mut empty = Files::open(vec![]);
        assert_eq!(empty.key(ctrl_e), Outcome::Stay);
    }
}
