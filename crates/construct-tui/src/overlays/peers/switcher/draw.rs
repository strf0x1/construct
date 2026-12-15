//! Drawing the `ctrl+g` peer switcher modal: cyan rounded frame, search line,
//! and scrollable table of local, peers, and wake lanes.
//!
//! The design choice: matches the model picker's layout (`Table` with
//! `SELECTED_BG` highlight and parked search cursor), tinted cyan for peers.

use super::super::tile;
use super::super::types::{PeerRow, clean, now};
use super::{Entry, Switcher, entries};
use crate::text::fit;
use crate::theme;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Cell, Clear, Padding, Paragraph, Row as TRow, Table};
use unicode_width::UnicodeWidthStr;

const MAX_W: u16 = 86;
const MAX_H: u16 = 22;

impl Switcher {
    pub(in super::super) fn render(
        &mut self,
        f: &mut Frame,
        area: Rect,
        rows: &[PeerRow],
        local_session: &str,
        local_busy: bool,
        focused: Option<(&str, Option<&str>)>,
    ) {
        let items = entries(rows, local_session, local_busy, focused, &self.query);
        self.selected = if items.is_empty() { 0 } else { self.selected.min(items.len() - 1) };
        let w = area.width.saturating_sub(2).clamp(24, MAX_W);
        let want = (items.len() as u16 + 7).clamp(10, MAX_H);
        let h = area.height.saturating_sub(2).min(want).max(6);
        let r = Rect::new(area.x + area.width.saturating_sub(w) / 2, area.y + area.height.saturating_sub(h) / 2, w, h)
            .intersection(area);
        f.render_widget(Clear, area);
        let edge = Style::new().fg(theme::CYAN);
        let block = Block::new()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(edge)
            .padding(Padding::horizontal(1))
            .title(Line::from(vec![
                Span::styled(" ⇄ ", Style::new().fg(theme::CYAN)),
                Span::styled("peers ", edge.add_modifier(Modifier::BOLD)),
            ]))
            .title_top(Line::from(Span::styled(format!(" {} ", items.len()), theme::faint())).right_aligned())
            .title_bottom(Line::from(Span::styled(" ↑↓ select · enter focus · esc close ", theme::faint())));
        let inner = block.inner(r);
        f.render_widget(block, r);
        let [search, rule, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Min(1)]).areas(inner);

        let (q, qstyle) = if self.query.is_empty() {
            ("search peers or lanes…", theme::faint())
        } else {
            (self.query.as_str(), Style::new().fg(Color::Rgb(235, 238, 255)))
        };
        f.render_widget(
            Paragraph::new(Line::from(vec![Span::styled("⌕ ", Style::new().fg(theme::CYAN)), Span::styled(q, qstyle)])),
            search,
        );
        f.render_widget(
            Paragraph::new(Line::from(Span::styled("─".repeat(rule.width as usize), theme::faint()))),
            rule,
        );

        if items.is_empty() {
            f.render_widget(Paragraph::new(Line::from(Span::styled("  no peer matches", theme::dim()))), body);
        } else {
            self.render_table(f, body, &items, rows.is_empty());
        }
        let cx = (search.x + 2 + self.query.width() as u16).min(search.right().saturating_sub(1));
        f.set_cursor_position(Position::new(cx, search.y));
    }

    fn render_table(&mut self, f: &mut Frame, area: Rect, items: &[Entry], no_peers: bool) {
        let at = now();
        let name_w = area.width.saturating_sub(26).max(12) as usize;
        let trows: Vec<TRow> =
            items.iter().enumerate().map(|(i, e)| row(e, i == self.selected, name_w, at, no_peers)).collect();
        let widths = [Constraint::Length(1), Constraint::Min(12), Constraint::Length(18), Constraint::Length(1)];
        let table =
            Table::new(trows, widths).column_spacing(1).row_highlight_style(Style::new().bg(theme::SELECTED_BG));
        self.table.select(Some(self.selected));
        f.render_stateful_widget(table, area, &mut self.table);
    }
}

fn row(e: &Entry, sel: bool, name_w: usize, at: u64, no_peers: bool) -> TRow<'static> {
    let mark = if sel { Span::styled("▸", Style::new().fg(theme::CYAN)) } else { Span::raw(" ") };
    match e {
        Entry::Local { session, busy, current } => {
            let status = if *busy {
                Span::styled("working", Style::new().fg(theme::ACCENT2))
            } else {
                Span::styled("ready", Style::new().fg(theme::GREEN))
            };
            let mut label = vec![
                Span::styled("◆ ", Style::new().fg(theme::ACCENT2)),
                Span::styled("local", Style::new().add_modifier(Modifier::BOLD)),
            ];
            if !session.is_empty() {
                let short = session.split_once('-').map_or(session.as_str(), |(_, r)| r);
                label.push(Span::styled(format!("  {short}"), theme::faint()));
            }
            if no_peers {
                label.push(Span::styled("  (no hub peers yet)", theme::faint()));
            }
            TRow::new([
                Cell::from(mark),
                Cell::from(Line::from(label)),
                Cell::from(Line::from(status).right_aligned()),
                Cell::from(Span::styled(if *current { "✓" } else { " " }, Style::new().fg(theme::GREEN))),
            ])
        }
        Entry::Peer { row, current } => {
            let d = tile::display(row, at);
            let (glyph, color) = tile::look(d);
            let mut label = vec![
                Span::styled(format!("{glyph} "), Style::new().fg(color)),
                Span::styled(fit(&row.id, name_w), Style::new().add_modifier(Modifier::BOLD)),
            ];
            if !row.questions.is_empty() {
                label.push(Span::styled(format!(" ?{}", row.questions.len()), Style::new().fg(theme::ORANGE)));
            }
            if row.attention() > 0 {
                label.push(Span::styled(
                    format!(" !{}", row.attention()),
                    Style::new().fg(theme::RED).add_modifier(Modifier::BOLD),
                ));
            }
            if let Some((model, set)) = &row.model {
                let short = model.rsplit('/').next().unwrap_or(model);
                let st = if *set { Style::new().fg(theme::ACCENT2) } else { theme::dim() };
                label.push(Span::styled(format!("  {short}"), st));
            }
            if let Some(ver) = &row.version {
                label.push(Span::styled(format!("  v{}", clean(ver)), theme::faint()));
            }
            TRow::new([
                Cell::from(mark),
                Cell::from(Line::from(label)),
                Cell::from(Line::from(Span::styled(d.word(), Style::new().fg(color))).right_aligned()),
                Cell::from(Span::styled(if *current { "✓" } else { " " }, Style::new().fg(theme::CYAN))),
            ])
        }
        Entry::Lane { lane, current, .. } => {
            let color = match lane.attention.as_deref() {
                Some("error") => theme::RED,
                Some("permission") => theme::ORANGE,
                _ if lane.state == "working" => theme::CYAN,
                _ => theme::DIM,
            };
            let mut label = vec![
                Span::styled("  └ ", theme::faint()),
                Span::styled(fit(&clean(&lane.session), name_w.saturating_sub(4)), Style::new().fg(color)),
            ];
            if lane.attention.is_some() {
                label.push(Span::styled(" !", Style::new().fg(theme::RED).add_modifier(Modifier::BOLD)));
            }
            let st = format!("turn {} {}", lane.turn, clean(&lane.state));
            TRow::new([
                Cell::from(mark),
                Cell::from(Line::from(label)),
                Cell::from(Line::from(Span::styled(st, Style::new().fg(color))).right_aligned()),
                Cell::from(Span::styled(if *current { "✓" } else { " " }, Style::new().fg(theme::CYAN))),
            ])
        }
    }
}
