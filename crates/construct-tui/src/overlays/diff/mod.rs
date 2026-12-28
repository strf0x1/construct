//! The `/diff` popout (#74): every file edited this session, colorized and
//! scrollable. Right-docked on wide terminals so the transcript stays
//! visible; a centered modal on narrow ones. `Tab`/`]` jump between files,
//! `y` copies the combined raw diff.

use crate::theme;
use crate::transcript::edits::SessionDiff;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph};
use std::collections::HashSet;

const WIDE_MIN: u16 = 100;
const MAX_W: u16 = 120;

#[derive(Debug, PartialEq)]
pub(crate) enum Outcome {
    Stay,
    Close,
    Copy(String),
}

pub(crate) struct DiffPopout {
    entries: Vec<SessionDiff>,
    lines: Vec<Line<'static>>,
    starts: Vec<usize>,
    width: usize,
    scroll: usize,
    max_scroll: usize,
    total_added: usize,
    total_removed: usize,
    unique_files: usize,
}

impl DiffPopout {
    pub(crate) fn open(entries: Vec<SessionDiff>) -> Self {
        let total_added = entries.iter().map(|e| e.added).sum();
        let total_removed = entries.iter().map(|e| e.removed).sum();
        let unique_files = entries.iter().map(|e| e.path.as_str()).collect::<HashSet<_>>().len();
        Self {
            entries,
            lines: Vec::new(),
            starts: Vec::new(),
            width: 0,
            scroll: 0,
            max_scroll: 0,
            total_added,
            total_removed,
            unique_files,
        }
    }

    pub(crate) fn scroll_by(&mut self, delta: isize) {
        self.scroll = self.scroll.saturating_add_signed(delta).min(self.max_scroll);
    }

    pub(crate) fn key(&mut self, k: KeyEvent) -> Outcome {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        match k.code {
            KeyCode::Char('c' | 'd') if ctrl => return Outcome::Close,
            KeyCode::Esc | KeyCode::Char('q') => return Outcome::Close,
            KeyCode::Char('d') if alt => return Outcome::Close,
            KeyCode::Char('y') => {
                let mut out = String::new();
                for e in &self.entries {
                    out.push_str(&format!("--- {}\n{}\n", e.path, e.text));
                }
                return Outcome::Copy(out);
            }
            KeyCode::Up | KeyCode::Char('k') => self.scroll_by(-1),
            KeyCode::Down | KeyCode::Char('j') => self.scroll_by(1),
            KeyCode::PageUp => self.scroll_by(-10),
            KeyCode::PageDown | KeyCode::Char(' ') => self.scroll_by(10),
            KeyCode::Home | KeyCode::Char('g') => self.scroll = 0,
            KeyCode::End | KeyCode::Char('G') => self.scroll = self.max_scroll,
            KeyCode::Tab | KeyCode::Char(']') => {
                self.scroll = self.starts.iter().find(|&&s| s > self.scroll).copied().unwrap_or(self.max_scroll);
            }
            KeyCode::BackTab | KeyCode::Char('[') => {
                self.scroll = self.starts.iter().rev().find(|&&s| s < self.scroll).copied().unwrap_or(0);
            }
            _ => {}
        }
        Outcome::Stay
    }

    fn layout(&mut self, inner_w: usize) {
        if self.width == inner_w {
            return;
        }
        self.width = inner_w;
        self.lines.clear();
        self.starts.clear();
        for e in &self.entries {
            self.starts.push(self.lines.len());
            self.lines.push(Line::from(vec![
                Span::styled(format!("  ▸ {}  ", e.path), Style::new().fg(theme::CYAN).add_modifier(Modifier::BOLD)),
                Span::styled(format!("+{}", e.added), Style::new().fg(theme::GREEN)),
                Span::styled(format!(" −{}", e.removed), Style::new().fg(theme::RED)),
            ]));
            self.lines.push(Line::from(Span::styled("─".repeat(inner_w), theme::faint())));
            self.lines.extend(crate::transcript::diff::render(&e.text, &e.path, inner_w, false, usize::MAX));
            self.lines.push(Line::default());
        }
    }

    pub(crate) fn render(&mut self, f: &mut Frame, area: Rect) -> Rect {
        let r = if area.width >= WIDE_MIN {
            let w = ((area.width as usize * 56) / 100).clamp(52, MAX_W as usize) as u16;
            let h = area.height.saturating_sub(2).max(8);
            Rect::new(area.x + area.width.saturating_sub(w), area.y, w, h)
        } else {
            let w = area.width.saturating_sub(2).clamp(24, MAX_W);
            let h = area.height.saturating_sub(2).clamp(8, area.height);
            Rect::new(area.x + area.width.saturating_sub(w) / 2, area.y + area.height.saturating_sub(h) / 2, w, h)
        };
        let inner_w = r.width.saturating_sub(4).max(1) as usize;
        self.layout(inner_w);
        let rows = r.height.saturating_sub(2) as usize;
        self.max_scroll = self.lines.len().saturating_sub(rows);
        self.scroll = self.scroll.min(self.max_scroll);
        let word = if self.unique_files == 1 { "file" } else { "files" };
        let title = Line::from(vec![
            Span::styled(" diff ", Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD)),
            Span::styled(format!("· {} {word} · ", self.unique_files), theme::dim()),
            Span::styled(format!("+{}", self.total_added), Style::new().fg(theme::GREEN)),
            Span::styled(format!(" −{} ", self.total_removed), Style::new().fg(theme::RED)),
        ]);
        let hint = if self.max_scroll > 0 {
            let end = (self.scroll + rows).min(self.lines.len());
            format!(
                " ↑↓/jk scroll · tab/[] file · y copy · esc close · {}-{}/{} ",
                self.scroll + 1,
                end,
                self.lines.len()
            )
        } else {
            " ↑↓/jk scroll · tab/[] file · y copy · esc close ".to_string()
        };
        let block = Block::new()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(theme::accent())
            .padding(Padding::horizontal(1))
            .title(title)
            .title_bottom(Line::from(Span::styled(hint, theme::faint())));
        f.render_widget(Clear, r);
        let body = block.inner(r);
        f.render_widget(block, r);
        let last = (self.scroll + rows).min(self.lines.len());
        let shown = self.lines.get(self.scroll..last).unwrap_or(&[]).to_vec();
        f.render_widget(Paragraph::new(shown), body);
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn entry(path: &str, text: &str) -> SessionDiff {
        SessionDiff { path: path.into(), added: 1, removed: 1, text: text.into() }
    }

    fn press(v: &mut DiffPopout, code: KeyCode) {
        v.key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn right_docked_on_wide_and_centered_on_narrow() {
        let mut v = DiffPopout::open(vec![entry("a.rs", "@@ -1 +1 @@\n-old\n+new\n")]);
        let mut term = Terminal::new(TestBackend::new(140, 40)).unwrap();
        let mut r = Rect::default();
        term.draw(|f| r = v.render(f, f.area())).unwrap();
        assert_eq!(r.x + r.width, 140);
        assert!(r.x > 0);
        let mut v2 = DiffPopout::open(vec![entry("a.rs", "@@ -1 +1 @@\n-old\n+new\n")]);
        let mut term2 = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let mut r2 = Rect::default();
        term2.draw(|f| r2 = v2.render(f, f.area())).unwrap();
        assert_eq!(r2.x, (80u16.saturating_sub(r2.width)) / 2);
        assert_eq!(r2.y, (24u16.saturating_sub(r2.height)) / 2);
    }

    #[test]
    fn tab_jumps_between_files_and_y_copies_diff() {
        let mut v =
            DiffPopout::open(vec![entry("a.rs", "@@ -1 +1 @@\n-old\n+new\n"), entry("b.rs", "@@ -1 +1 @@\n-x\n+y\n")]);
        let mut term = Terminal::new(TestBackend::new(120, 30)).unwrap();
        term.draw(|f| {
            v.render(f, f.area());
        })
        .unwrap();
        assert_eq!(v.starts.len(), 2);
        press(&mut v, KeyCode::Tab);
        assert_eq!(v.scroll, v.starts[1]);
        press(&mut v, KeyCode::BackTab);
        assert_eq!(v.scroll, 0);
        assert!(
            matches!(v.key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE)), Outcome::Copy(t) if t.contains("--- a.rs") && t.contains("--- b.rs"))
        );
        assert_eq!(v.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)), Outcome::Close);
        assert_eq!(v.key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::ALT)), Outcome::Close);
    }
}
