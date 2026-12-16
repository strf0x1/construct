//! Drawing the files overlay: a model-picker-shaped list of session files,
//! or the read-only viewer with a title, truncated notice, scroll position
//! and footer key hints.

use super::list::Op;
use super::{Files, Viewer};
use crate::text::fit;
use crate::theme;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Cell, Clear, Padding, Paragraph, Row, Table, Wrap};
use unicode_width::UnicodeWidthStr;

const SELECTED_BG: Color = Color::Rgb(44, 48, 72);
const MAX_W: u16 = 112;
const MAX_H: u16 = 26;
const VIEW_W: u16 = 140;
const VIEW_H: u16 = 44;

impl Files {
    pub(crate) fn render(&mut self, f: &mut Frame, area: Rect) {
        if let Some(v) = self.view.as_mut() {
            render_viewer(f, area, v);
        } else {
            self.render_picker(f, area);
        }
    }

    fn render_picker(&mut self, f: &mut Frame, area: Rect) {
        let w = area.width.saturating_sub(2).clamp(24, MAX_W);
        let want = (self.entries.len().max(self.shown.len()) as u16 + 6).clamp(8, MAX_H);
        let h = area.height.saturating_sub(2).min(want).max(6);
        let r = Rect::new(area.x + area.width.saturating_sub(w) / 2, area.y + area.height.saturating_sub(h) / 2, w, h)
            .intersection(area);
        f.render_widget(Clear, area);
        let count = if self.shown.len() == self.entries.len() {
            format!(" {} ", self.entries.len())
        } else {
            format!(" {}/{} ", self.shown.len(), self.entries.len())
        };
        let hint = if r.width < 68 {
            " ↑↓ · enter view · ctrl+e edit · esc "
        } else {
            " ↑↓ select · enter view · ctrl+e edit · esc close "
        };
        let title = Line::from(vec![
            Span::styled(" ◆ ", Style::new().fg(theme::ACCENT2)),
            Span::styled("files ", Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD)),
            Span::styled("session", Style::new().fg(theme::DIM)),
        ]);
        let block = Block::new()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(theme::ACCENT))
            .padding(Padding::horizontal(1))
            .title(title)
            .title_top(Line::from(Span::styled(count, theme::faint())).right_aligned())
            .title_bottom(Line::from(Span::styled(hint, theme::faint())));
        let inner = block.inner(r);
        f.render_widget(block, r);
        let [search, rule, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Min(1)]).areas(inner);
        let (q, qstyle) = if self.query.is_empty() {
            ("filter files by path…", theme::faint())
        } else {
            (self.query.as_str(), Style::new().fg(theme::SOFT))
        };
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("⌕ ", Style::new().fg(theme::ACCENT2)),
                Span::styled(q, qstyle),
            ])),
            search,
        );
        f.render_widget(
            Paragraph::new(Line::from(Span::styled("─".repeat(rule.width as usize), theme::faint()))),
            rule,
        );
        if self.shown.is_empty() {
            let msg = if self.entries.is_empty() {
                "  no files created or edited in this session yet"
            } else {
                "  no matching files"
            };
            f.render_widget(Paragraph::new(Line::from(Span::styled(msg, theme::dim()))), body);
        } else {
            let path_w = body.width.saturating_sub(1 + 8 + 2) as usize;
            let rows = self.shown.iter().enumerate().map(|(n, &i)| {
                let e = &self.entries[i];
                let sel = n == self.selected;
                let mark = if sel { Span::styled("▸", Style::new().fg(theme::ACCENT2)) } else { Span::raw(" ") };
                let path_style = if sel {
                    Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD)
                } else {
                    Style::new().fg(theme::SOFT)
                };
                let op_style = match e.op {
                    Op::Created => Style::new().fg(theme::GREEN),
                    Op::Rewrote => Style::new().fg(theme::YELLOW),
                    Op::Edited => Style::new().fg(theme::CYAN),
                };
                Row::new([
                    Cell::from(mark),
                    Cell::from(Span::styled(fit(&e.display, path_w), path_style)),
                    Cell::from(Line::from(Span::styled(e.op.label(), op_style)).right_aligned()),
                ])
            });
            let table = Table::new(rows, [Constraint::Length(1), Constraint::Min(8), Constraint::Length(8)])
                .column_spacing(1)
                .row_highlight_style(Style::new().bg(SELECTED_BG));
            self.table.select(Some(self.selected));
            f.render_stateful_widget(table, body, &mut self.table);
        }
        f.set_cursor_position(Position::new(
            search.x.saturating_add(2 + self.query.width() as u16).min(search.right().saturating_sub(1)),
            search.y,
        ));
    }
}

fn render_viewer(f: &mut Frame, area: Rect, v: &mut Viewer) {
    let w = area.width.saturating_sub(2).clamp(24, VIEW_W);
    let h = area.height.saturating_sub(2).clamp(8, VIEW_H);
    let r = Rect::new(area.x + area.width.saturating_sub(w) / 2, area.y + area.height.saturating_sub(h) / 2, w, h)
        .intersection(area);
    f.render_widget(Clear, area);
    let hint = if r.width < 72 {
        " ↑↓ scroll · ctrl+e edit · esc back "
    } else {
        " ↑↓ j/k scroll · pgup/pgdn · home/end · ctrl+e edit · esc back "
    };
    let display = v.display.clone();
    let note = v.note();
    let inner_h = h.saturating_sub(2);
    let body_h = inner_h.saturating_sub(if note.is_some() { 2 } else { 0 });
    let width = w.saturating_sub(4).max(10) as usize;
    let (scroll, total) = v.prepare(width, body_h);
    let position = if total == 0 { String::new() } else { format!(" {}/{} ", scroll as usize + 1, total) };
    let title = Line::from(vec![
        Span::styled(" ◆ ", Style::new().fg(theme::ACCENT2)),
        Span::styled(
            fit(&display, w.saturating_sub(12) as usize),
            Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD),
        ),
    ]);
    let block = Block::new()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(theme::ACCENT))
        .padding(Padding::horizontal(1))
        .title(title)
        .title_top(Line::from(Span::styled(position, theme::faint())).right_aligned())
        .title_bottom(Line::from(Span::styled(hint, theme::faint())));
    let inner = block.inner(r);
    f.render_widget(block, r);
    let body = if let Some(note) = note {
        let [note_area, rule, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Min(1)]).areas(inner);
        f.render_widget(Paragraph::new(Line::from(Span::styled(note, Style::new().fg(theme::YELLOW)))), note_area);
        f.render_widget(
            Paragraph::new(Line::from(Span::styled("─".repeat(rule.width as usize), theme::faint()))),
            rule,
        );
        body
    } else {
        inner
    };
    let lines = v.lines_slice();
    f.render_widget(Paragraph::new(lines.to_vec()).wrap(Wrap { trim: false }).scroll((scroll, 0)), body);
}
