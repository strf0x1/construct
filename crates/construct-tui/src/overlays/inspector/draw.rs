//! Rendering the Tool Inspector overlay: centered rounded box with a vim-style
//! `/` filter bar, a scrollable wave-grouped call list, and a syntax-tinted
//! output / diff / raw-args preview pane beside (or below) it.

use super::preview::{BRIGHT, fmt_ms, format_preview, status_icon};
use super::{Inspector, Pane, Scope};
use crate::text::fit;
use crate::theme;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Cell, Clear, Padding, Paragraph, Row, Table, Wrap};
use unicode_width::UnicodeWidthStr;

const MAX_W: u16 = 124;
const MAX_H: u16 = 30;
const SPLIT_FROM: u16 = 86;

impl Inspector {
    /// Draw the inspector over `area` and return the modal's outer `Rect` so
    /// `Motion` can animate its border, selection sweep, and close ghost.
    pub(crate) fn render(&mut self, f: &mut Frame, area: Rect) -> Rect {
        let w = area.width.saturating_sub(2).clamp(28, MAX_W);
        let h = area.height.saturating_sub(2).clamp(10, MAX_H);
        let r = Rect::new(area.x + area.width.saturating_sub(w) / 2, area.y + area.height.saturating_sub(h) / 2, w, h)
            .intersection(area);
        f.render_widget(Clear, area);

        let block = Block::new()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(theme::ACCENT))
            .padding(Padding::horizontal(1))
            .title(self.top_title())
            .title_top(Line::from(Span::styled(self.count_label(), theme::faint())).right_aligned())
            .title_bottom(Line::from(Span::styled(self.footer_hint(r.width), theme::faint())));
        let inner = block.inner(r);
        f.render_widget(block, r);

        let show_bar = self.searching || !self.query.is_empty();
        let body = if show_bar {
            let [bar, rule, rest] =
                Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Min(1)]).areas(inner);
            self.draw_search_bar(f, bar);
            f.render_widget(
                Paragraph::new(Line::from(Span::styled("─".repeat(rule.width as usize), theme::faint()))),
                rule,
            );
            rest
        } else {
            inner
        };

        let split = body.width >= SPLIT_FROM;
        let [list_area, out_area] = if split {
            Layout::horizontal([Constraint::Percentage(44), Constraint::Percentage(56)]).spacing(1).areas(body)
        } else {
            Layout::vertical([Constraint::Percentage(45), Constraint::Percentage(55)]).areas(body)
        };

        self.draw_list(f, list_area);
        self.draw_output(f, out_area, split);
        r
    }

    fn top_title(&self) -> Line<'static> {
        let mut spans = vec![
            Span::styled(" ◆ ", Style::new().fg(theme::ACCENT2)),
            Span::styled("inspector", Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD)),
        ];
        let scope = match self.scope {
            Scope::Turn => format!(" · turn {}", self.active_turn),
            Scope::Session => " · session".into(),
        };
        spans.push(Span::styled(scope, theme::dim()));
        if self.errors_only {
            spans.push(Span::styled(" · errors", Style::new().fg(theme::RED)));
        }
        if self.show_reasoning {
            spans.push(Span::styled(" · +thought", Style::new().fg(theme::ACCENT2)));
        }
        if self.show_args {
            spans.push(Span::styled(" · args", Style::new().fg(theme::CYAN)));
        }
        spans.push(Span::raw(" "));
        Line::from(spans)
    }

    fn count_label(&self) -> String {
        if self.shown.len() == self.items.len() {
            format!(" {} ", self.items.len())
        } else {
            format!(" {}/{} ", self.shown.len(), self.items.len())
        }
    }

    fn footer_hint(&self, width: u16) -> &'static str {
        if self.searching {
            " type to filter · enter apply · ctrl+u clear · esc cancel "
        } else if width >= 112 {
            " j/k select · [/] wave · tab pane · / filter · e err · s scope · r thought · i args · y copy · enter pin · esc "
        } else if width >= 90 {
            " j/k · [/] wave · tab · / filter · e err · s scope · r thought · i args · y copy · enter pin · esc "
        } else {
            " j/k · / filter · enter pin · y copy · esc "
        }
    }

    fn draw_search_bar(&self, f: &mut Frame, area: Rect) {
        let prefix = Span::styled("/", Style::new().fg(theme::ACCENT2).add_modifier(Modifier::BOLD));
        let (text, style) = if self.query.is_empty() {
            ("filter tool, path, command or output…", theme::faint())
        } else {
            (self.query.as_str(), Style::new().fg(BRIGHT))
        };
        f.render_widget(Paragraph::new(Line::from(vec![prefix, Span::styled(text, style)])), area);
        if self.searching {
            f.set_cursor_position(Position::new(
                area.x.saturating_add(1 + self.query.width() as u16).min(area.right().saturating_sub(1)),
                area.y,
            ));
        }
    }

    fn draw_list(&mut self, f: &mut Frame, area: Rect) {
        if self.shown.is_empty() {
            let msg = if self.items.is_empty() {
                "  no tool calls in this session yet"
            } else if self.errors_only {
                "  no failed calls match (press e for all)"
            } else {
                "  no matching calls (press s for session or esc)"
            };
            f.render_widget(Paragraph::new(Line::from(Span::styled(msg, theme::dim()))), area);
            return;
        }
        let multi_wave = {
            let first = self.items[self.shown[0]].wave;
            self.shown.iter().any(|&i| self.items[i].wave != first)
        };
        let mut display: Vec<Result<(usize, usize), usize>> = Vec::with_capacity(self.shown.len() + 4);
        let mut last_wave = None;
        for (pos, &idx) in self.shown.iter().enumerate() {
            let it = &self.items[idx];
            if multi_wave && last_wave != Some(it.wave) {
                display.push(Ok((it.turn, it.wave)));
                last_wave = Some(it.wave);
            }
            display.push(Err(pos));
        }
        let at = display.iter().position(|entry| *entry == Err(self.selected)).unwrap_or(0);
        let time_w = 6u16;
        let name_w = 10u16;
        let detail_w = area.width.saturating_sub(2 + 2 + name_w + time_w + 4) as usize;
        let list_focused = self.focus == Pane::List;

        let rows: Vec<Row> = display
            .iter()
            .map(|entry| match *entry {
                Ok((turn, wave)) => {
                    let heading = if self.scope == Scope::Session {
                        format!("turn {turn} · wave {wave}")
                    } else {
                        format!("wave {wave}")
                    };
                    Row::new([
                        Cell::from(""),
                        Cell::from(""),
                        Cell::from(Span::styled(heading, theme::faint())),
                        Cell::from(""),
                        Cell::from(""),
                    ])
                }
                Err(pos) => {
                    let it = &self.items[self.shown[pos]];
                    let sel = pos == self.selected;
                    let mark = if sel && list_focused {
                        Span::styled("▸", Style::new().fg(theme::ACCENT2))
                    } else if it.pinned {
                        Span::styled("◈", Style::new().fg(theme::ACCENT2))
                    } else {
                        Span::raw(" ")
                    };
                    let (icon, icon_col) = status_icon(it);
                    let name_style = if it.is_reasoning() {
                        Style::new().fg(theme::ACCENT2)
                    } else if sel {
                        Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD)
                    } else {
                        Style::new().fg(theme::ACCENT)
                    };
                    let detail = it.detail();
                    Row::new([
                        Cell::from(mark),
                        Cell::from(Span::styled(icon, Style::new().fg(icon_col))),
                        Cell::from(Span::styled(fit(it.title(), name_w as usize), name_style)),
                        Cell::from(Span::styled(fit(&detail, detail_w), theme::dim())),
                        Cell::from(Line::from(Span::styled(fmt_ms(it.ms), theme::faint())).right_aligned()),
                    ])
                }
            })
            .collect();

        let table = Table::new(
            rows,
            [
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(name_w),
                Constraint::Min(6),
                Constraint::Length(time_w),
            ],
        )
        .column_spacing(1)
        .row_highlight_style(Style::new().bg(theme::SELECTED_BG));
        self.table.select(Some(at));
        f.render_stateful_widget(table, area, &mut self.table);
    }

    fn draw_output(&mut self, f: &mut Frame, area: Rect, split: bool) {
        let border_style = if self.focus == Pane::Output { Style::new().fg(theme::ACCENT) } else { theme::faint() };
        let pane_block = if split {
            Block::new().borders(Borders::LEFT).border_style(border_style).padding(Padding::left(1))
        } else {
            Block::new().borders(Borders::TOP).border_style(border_style)
        };
        let inner = pane_block.inner(area);
        f.render_widget(pane_block, area);
        let Some(item) = self.current() else { return };

        let lines = format_preview(item, self.show_args, inner.width as usize);
        let max_scroll = lines.len().saturating_sub(inner.height as usize).min(usize::from(u16::MAX)) as u16;
        self.last_max_scroll = max_scroll;
        self.output_scroll = self.output_scroll.min(max_scroll);

        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).scroll((self.output_scroll, 0)), inner);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Item, Kind, Status};
    use super::*;
    use construct_core::tools::OutputKind;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn screen(w: u16, h: u16, ins: &mut Inspector) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| {
            ins.render(f, f.area());
        })
        .unwrap();
        let b = t.backend().buffer().clone();
        (0..h)
            .map(|y| (0..w).map(|x| b[(x, y)].symbol().to_string()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn renders_list_and_preview_on_wide_and_narrow_terminals() {
        let items = vec![
            Item {
                block_idx: 1,
                turn: 1,
                wave: 1,
                kind: Kind::Tool {
                    name: "read".into(),
                    detail: "src/main.rs".into(),
                    args: r#"{"path":"src/main.rs"}"#.into(),
                    out: OutputKind::Plain,
                    diff: None,
                    children: vec![],
                },
                status: Status::Ok,
                ms: 7,
                output: "fn main() {}\n".into(),
                pinned: false,
            },
            Item {
                block_idx: 2,
                turn: 1,
                wave: 2,
                kind: Kind::Tool {
                    name: "edit".into(),
                    detail: "src/main.rs".into(),
                    args: r#"{"path":"src/main.rs"}"#.into(),
                    out: OutputKind::Diff,
                    diff: Some((2, 1)),
                    children: vec![],
                },
                status: Status::Ok,
                ms: 14,
                output: "edited src/main.rs\n-old\n+new1\n+new2".into(),
                pinned: true,
            },
        ];
        let mut ins = Inspector::open(items, 1, 1);
        let wide = screen(110, 26, &mut ins);
        assert!(wide.contains("inspector") && wide.contains("+2") && wide.contains("−1"), "{wide}");
        assert!(wide.contains("◈ pinned") && wide.contains("+new1"), "{wide}");
        let narrow = screen(60, 22, &mut ins);
        assert!(narrow.contains("edit") && narrow.contains("+new1"), "{narrow}");
    }
}
