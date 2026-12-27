//! The `/prompt` overlay: the system prompt this session sends, in the
//! labelled sections `prompt_view` draws. Read-only; tab jumps between
//! sections and `y` copies the exact text.

use crate::prompt_view::{Page, page};
use crate::theme;
use construct_core::prompt::Prompt;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph};
use std::sync::Arc;

const MAX_W: u16 = 124;

#[derive(Debug, PartialEq)]
pub(crate) enum Outcome {
    Stay,
    Close,
    Copy(String),
}

pub(crate) struct PromptView {
    prompt: Arc<Prompt>,
    page: Page,
    /// The width `page` was laid out for; 0 before the first draw.
    width: usize,
    scroll: usize,
    max_scroll: usize,
}

impl PromptView {
    pub(crate) fn open(prompt: Arc<Prompt>) -> Self {
        Self { prompt, page: Page::default(), width: 0, scroll: 0, max_scroll: 0 }
    }

    pub(crate) fn key(&mut self, k: KeyEvent) -> Outcome {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Char('c' | 'd') if ctrl => return Outcome::Close,
            KeyCode::Esc | KeyCode::Char('q') => return Outcome::Close,
            KeyCode::Char('y') => return Outcome::Copy(self.prompt.text()),
            KeyCode::Up | KeyCode::Char('k') => self.scroll = self.scroll.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.scroll += 1,
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(10),
            KeyCode::PageDown | KeyCode::Char(' ') => self.scroll += 10,
            KeyCode::Home | KeyCode::Char('g') => self.scroll = 0,
            KeyCode::End | KeyCode::Char('G') => self.scroll = self.max_scroll,
            KeyCode::Tab => {
                let next = self.page.starts.iter().find(|&&s| s > self.scroll);
                self.scroll = next.copied().unwrap_or(self.max_scroll);
            }
            KeyCode::BackTab => {
                let back = self.page.starts.iter().rev().find(|&&s| s < self.scroll);
                self.scroll = back.copied().unwrap_or(0);
            }
            _ => {}
        }
        self.scroll = self.scroll.min(self.max_scroll);
        Outcome::Stay
    }

    pub(crate) fn render(&mut self, f: &mut Frame, area: Rect) {
        let w = area.width.saturating_sub(2).clamp(24, MAX_W);
        let r = Rect::new(area.x + area.width.saturating_sub(w) / 2, area.y, w, area.height).intersection(area);
        let inner = r.width.saturating_sub(4).max(1) as usize;
        if self.width != inner {
            self.page = page(&self.prompt, &[], inner);
            self.width = inner;
        }
        let rows = r.height.saturating_sub(2) as usize;
        self.max_scroll = self.page.lines.len().saturating_sub(rows);
        self.scroll = self.scroll.min(self.max_scroll);
        let hint = if r.width < 72 {
            " ↑↓ · tab section · y copy · esc "
        } else {
            " ↑↓ j/k scroll · tab next section · home/end · y copy text · esc close "
        };
        let title = Line::from(vec![
            Span::styled(" ◆ ", Style::new().fg(theme::ACCENT2)),
            Span::styled("system prompt ", Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD)),
            Span::styled("this session ", theme::dim()),
        ]);
        let last = (self.scroll + rows).min(self.page.lines.len());
        let position = format!(" {}-{last}/{} ", self.scroll + 1, self.page.lines.len());
        let block = Block::new()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(theme::accent())
            .padding(Padding::horizontal(1))
            .title(title)
            .title_top(Line::from(Span::styled(position, theme::faint())).right_aligned())
            .title_bottom(Line::from(Span::styled(hint, theme::faint())));
        f.render_widget(Clear, area);
        let body = block.inner(r);
        f.render_widget(block, r);
        let shown = self.page.lines.get(self.scroll..last).unwrap_or(&[]).to_vec();
        f.render_widget(Paragraph::new(shown), body);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use construct_core::prompt::{Kind, Section};

    #[test]
    fn tab_walks_the_sections_and_y_copies_the_exact_text() {
        let section = |name| Section { kind: Kind::Live, name, text: "\n# H\nline\n".repeat(20), note: None };
        let prompt = Arc::new(Prompt { sections: vec![section("One"), section("Two")], left_out: vec![] });
        let mut v = PromptView::open(prompt.clone());
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 20)).unwrap();
        term.draw(|f| v.render(f, f.area())).unwrap();
        let press = |v: &mut PromptView, code| v.key(KeyEvent::new(code, KeyModifiers::NONE));
        press(&mut v, KeyCode::Tab);
        assert_eq!(v.scroll, v.page.starts[0]);
        press(&mut v, KeyCode::Tab);
        assert_eq!(v.scroll, v.page.starts[1]);
        press(&mut v, KeyCode::Tab);
        assert_eq!(v.scroll, v.max_scroll, "past the last section is the end");
        press(&mut v, KeyCode::BackTab);
        assert_eq!(v.scroll, v.page.starts[1]);
        assert_eq!(press(&mut v, KeyCode::Char('y')), Outcome::Copy(prompt.text()));
        assert_eq!(press(&mut v, KeyCode::Esc), Outcome::Close);
    }
}
