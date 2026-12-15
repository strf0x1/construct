//! Drawing the setup box: a rounded modal over the transcript, a list of the
//! servers probing found and a line to type any other url. Real ratatui widgets
//! (`Block`, `Paragraph`, `Clear`), the same shape as the model picker.

use super::Setup;
use crate::text;
use crate::theme;
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Padding, Paragraph};
use unicode_width::UnicodeWidthStr;

const MAX_W: u16 = 84;
const MAX_H: u16 = 20;

impl Setup {
    /// Draw the box over `area`, cursor in the url line while typing.
    pub(crate) fn render(&mut self, f: &mut Frame, area: Rect) {
        let rows = self.entries.len().max(1) as u16;
        let w = area.width.saturating_sub(2).clamp(24, MAX_W);
        let want = (rows + (self.typing as u16) * 2 + 4).clamp(8, MAX_H);
        let h = area.height.saturating_sub(2).min(want).max(6);
        let r = Rect::new(area.x + area.width.saturating_sub(w) / 2, area.y + area.height.saturating_sub(h) / 2, w, h)
            .intersection(area);
        f.render_widget(Clear, area);
        let title = Line::from(vec![
            Span::styled(" ✦ ", Style::new().fg(theme::ACCENT2)),
            Span::styled("setup ", Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD)),
            Span::styled("add a provider", Style::new().fg(theme::ACCENT2)),
        ]);
        let hint = if self.typing { " enter add · esc back " } else { " ↑↓ select · enter add · esc close " };
        let block = Block::new()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(theme::ACCENT))
            .padding(Padding::horizontal(1))
            .title(title)
            .title_bottom(Line::from(Span::styled(hint, theme::faint())));
        let inner = block.inner(r);
        f.render_widget(block, r);

        let mut y = inner.y;
        // While probing is still running, say so instead of showing a bare list.
        if self.probing && !self.typing {
            let line = Line::from(vec![
                Span::styled("⠋ ", Style::new().fg(theme::ACCENT2)),
                Span::styled("looking for local servers…", theme::dim()),
            ]);
            f.render_widget(Paragraph::new(line), Rect::new(inner.x, y, inner.width, 1));
            y += 1;
        }
        if self.typing {
            let line = Line::from(vec![
                Span::styled("url ", Style::new().fg(theme::ACCENT2)),
                Span::styled(
                    if self.query.is_empty() { "http://…" } else { self.query.as_str() },
                    if self.query.is_empty() { theme::faint() } else { Style::new().fg(theme::SOFT) },
                ),
            ]);
            f.render_widget(Paragraph::new(line), Rect::new(inner.x, y, inner.width, 1));
            y += 1;
            f.render_widget(
                Paragraph::new(Line::from(Span::styled("─".repeat(inner.width as usize), theme::faint()))),
                Rect::new(inner.x, y, inner.width, 1),
            );
            y += 1;
        }
        for (n, e) in self.entries.iter().enumerate() {
            if y >= inner.y + inner.height {
                break;
            }
            let sel = !self.typing && n == self.selected;
            let style = if sel {
                Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD)
            } else {
                Style::new().fg(theme::SOFT)
            };
            let mark = if sel { " ❯ " } else { "   " };
            let label = if e.custom { format!("+ {}", e.label) } else { e.label.clone() };
            let room = (inner.width as usize).saturating_sub(mark.width() + label.width() + 2);
            let line = Line::from(vec![
                Span::styled(mark, style),
                Span::styled(label, style),
                Span::styled(format!("  {}", text::fit(&e.detail, room)), theme::faint()),
            ]);
            f.render_widget(Paragraph::new(line), Rect::new(inner.x, y, inner.width, 1));
            y += 1;
        }
        if self.typing {
            f.set_cursor_position(Position::new(
                (inner.x + 4 + self.query.width() as u16).min(r.x + r.width - 2),
                r.y + 1,
            ));
        }
    }
}
