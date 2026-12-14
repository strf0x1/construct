//! Drawing the picker: a rounded box centered over the transcript, a search
//! line, a table of models and, when there is room, the highlighted model's
//! details beside it. Real ratatui widgets (`Table`, `Paragraph`, `Block`)
//! rather than hand-padded lines: the table scrolls itself to the selection.

use super::{Group, Picker, Row, Target};
use crate::text::fit;
use crate::theme;
use construct_core::models::{Pricing, short_tokens};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Cell, Clear, Padding, Paragraph, Row as TRow, Table, Wrap};
use unicode_width::UnicodeWidthStr;

const SELECTED_BG: Color = Color::Rgb(44, 48, 72);
const CHIP_BG: Color = Color::Rgb(36, 40, 59);
/// Inner width from which the details sit beside the list.
const SPLIT_FROM: u16 = 86;
const DETAIL_W: u16 = 38;
const MAX_W: u16 = 112;
const MAX_H: u16 = 26;

impl Picker {
    /// Draw the picker over `area` and park the cursor in its search line.
    pub(crate) fn render(&mut self, f: &mut Frame, area: Rect) {
        let w = area.width.saturating_sub(2).clamp(20, MAX_W);
        // Aliases get a blank line, a heading and one line each in the details;
        // ask for that room only when a row has them.
        let aliases = self.rows.iter().map(|r| r.aliases.len()).max().unwrap_or(0) as u16;
        let alias_room = if aliases > 0 { aliases + 2 } else { 0 };
        let want = (self.rows.len() as u16 + 6 + alias_room).clamp(20, MAX_H);
        let h = area.height.saturating_sub(2).min(want).max(6);
        let r = Rect::new(area.x + area.width.saturating_sub(w) / 2, area.y + area.height.saturating_sub(h) / 2, w, h)
            .intersection(area);
        // A modal: the transcript behind it is wiped, not left peeking out at the edges.
        f.render_widget(Clear, area);
        let (edge, title, hint) = match &self.target {
            Target::Local => (
                Style::new().fg(theme::ACCENT),
                Line::from(vec![
                    Span::styled(" ◆ ", Style::new().fg(theme::ACCENT2)),
                    Span::styled("models ", Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD)),
                ]),
                " ↑↓ select · enter switch · esc close ",
            ),
            Target::Peer { id, .. } => (
                Style::new().fg(theme::CYAN),
                Line::from(vec![
                    Span::styled(" ⇄ ", Style::new().fg(theme::CYAN).add_modifier(Modifier::BOLD)),
                    Span::styled(format!("Model for {id} "), Style::new().fg(theme::CYAN).add_modifier(Modifier::BOLD)),
                    Span::styled("(hub override) ", Style::new().fg(theme::ACCENT2)),
                ]),
                " ↑↓ select · enter set override · esc close ",
            ),
        };
        let count = if self.shown.len() == self.rows.len() {
            format!(" {} ", self.rows.len())
        } else {
            format!(" {}/{} ", self.shown.len(), self.rows.len())
        };
        let block = Block::new()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(edge)
            .padding(Padding::horizontal(1))
            .title(title)
            .title_top(Line::from(Span::styled(count, theme::faint())).right_aligned())
            .title_bottom(Line::from(Span::styled(hint, theme::faint())));
        let inner = block.inner(r);
        f.render_widget(block, r);
        let [search, rule, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Length(1), Constraint::Min(1)]).areas(inner);

        let (q, qstyle) = if self.query.is_empty() {
            ("search models…", theme::faint())
        } else {
            (self.query.as_str(), Style::new().fg(Color::Rgb(235, 238, 255)))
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

        let split = inner.width >= SPLIT_FROM;
        let [list, side] = if split {
            Layout::horizontal([Constraint::Min(30), Constraint::Length(DETAIL_W)]).spacing(2).areas(body)
        } else {
            [body, Rect::default()]
        };
        self.list_table(f, list);
        if split && let Some(row) = self.current() {
            f.render_widget(
                Paragraph::new(details(row, self.groups.get(&row.provider), &self.target))
                    .wrap(Wrap { trim: false })
                    .block(side_block()),
                side,
            );
        }
        f.set_cursor_position(Position::new(search.x + 2 + self.query.width() as u16, search.y));
    }

    fn list_table(&mut self, f: &mut Frame, area: Rect) {
        if self.shown.is_empty() {
            f.render_widget(Paragraph::new(Line::from(Span::styled("  no model matches", theme::dim()))), area);
            return;
        }
        // marker, name, window, price, running-model check; one blank between each
        let (marker, ctx, price, check) = (1u16, 6u16, 11u16, 1u16);
        let name_w = area.width.saturating_sub(marker + ctx + price + check + 4) as usize;
        let head = Style::new().fg(theme::DIM);
        let header = TRow::new([
            Cell::from(""),
            Cell::from(Span::styled("Model", head)),
            Cell::from(Line::from(Span::styled("Ctx", head)).right_aligned()),
            Cell::from(Line::from(Span::styled("$/M in·out", head)).right_aligned()),
            Cell::from(""),
        ]);
        let lines = self.lines();
        let at = lines.iter().position(|l| *l == Err(self.selected)).unwrap_or(0);
        let rows: Vec<TRow> = lines
            .iter()
            .map(|line| {
                let n = match *line {
                    Ok(provider) => {
                        let (text, style) = match self.groups.get(provider) {
                            Some(g) if g.down => (g.title.as_str(), Style::new().fg(theme::YELLOW)),
                            Some(g) => (g.title.as_str(), theme::faint()),
                            None => (provider, theme::faint()),
                        };
                        return TRow::new([Cell::from(""), Cell::from(Span::styled(fit(text, name_w), style))]);
                    }
                    Err(n) => n,
                };
                let r = &self.rows[self.shown[n]];
                let sel = n == self.selected;
                let mark = if sel { Span::styled("▸", Style::new().fg(theme::ACCENT2)) } else { Span::raw(" ") };
                let id =
                    if sel { Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD) } else { theme::accent() };
                TRow::new([
                    Cell::from(mark),
                    Cell::from(name_cell(r, name_w, id)),
                    Cell::from(
                        Line::from(Span::styled(short_tokens(r.window), Style::new().fg(theme::CYAN))).right_aligned(),
                    ),
                    Cell::from(Line::from(price_span(r.pricing)).right_aligned()),
                    Cell::from(Span::styled(if r.current { "✓" } else { " " }, Style::new().fg(theme::GREEN))),
                ])
            })
            .collect();
        let widths = [
            Constraint::Length(marker),
            Constraint::Min(8),
            Constraint::Length(ctx),
            Constraint::Length(price),
            Constraint::Length(check),
        ];
        let table =
            Table::new(rows, widths).header(header).column_spacing(1).row_highlight_style(Style::new().bg(SELECTED_BG));
        self.table.select(Some(at));
        f.render_stateful_widget(table, area, &mut self.table);
    }
}

fn side_block() -> Block<'static> {
    Block::new().borders(Borders::LEFT).border_style(theme::faint()).padding(Padding::left(1))
}

/// The id, then the label in what room is left, cut with an ellipsis.
fn name_cell(r: &Row, room: usize, id_style: Style) -> Line<'static> {
    let id = fit(&r.id, room);
    let left = room.saturating_sub(id.width() + 2);
    let mut spans = vec![Span::styled(id, id_style)];
    if !r.label.is_empty() && left >= 6 {
        spans.push(Span::styled(format!("  {}", fit(&r.label, left)), theme::dim()));
    }
    Line::from(spans)
}

fn price_span(p: Option<Pricing>) -> Span<'static> {
    match p {
        None => Span::styled("—", theme::faint()),
        Some(p) if p.prompt == 0.0 && p.completion == 0.0 => Span::styled("free", Style::new().fg(theme::GREEN)),
        Some(p) => Span::styled(format!("${}·{}", money(p.prompt), money(p.completion)), theme::dim()),
    }
}

/// `5`, `0.15`, `2.5`: no trailing zeros.
fn money(x: f64) -> String {
    let s = format!("{x:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The pane beside the list: name, chips, description, then the numbers
/// that decide whether to switch.
fn details(r: &Row, group: Option<&Group>, target: &Target) -> Vec<Line<'static>> {
    let title = if r.label.is_empty() { r.id.clone() } else { r.label.clone() };
    let mut out = vec![Line::from(Span::styled(title, Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD)))];
    if !r.label.is_empty() {
        out.push(Line::from(Span::styled(r.id.clone(), theme::dim())));
    }
    if !r.tags.is_empty() {
        let mut chips = vec![];
        for t in &r.tags {
            chips.push(Span::styled(format!(" {t} "), Style::new().fg(theme::CYAN).bg(CHIP_BG)));
            chips.push(Span::raw(" "));
        }
        out.push(Line::default());
        out.push(Line::from(chips));
    }
    if !r.description.is_empty() {
        out.push(Line::default());
        out.push(Line::from(Span::styled(r.description.clone(), theme::dim())));
    }
    out.push(Line::default());
    let kv = |k: &str, v: String| {
        Line::from(vec![
            Span::styled(format!("{k:<12}"), theme::faint()),
            Span::styled(v, Style::new().fg(theme::CYAN)),
        ])
    };
    if !r.aliases.is_empty() {
        out.push(Line::default());
        out.push(Line::from(Span::styled("Aliases", theme::faint())));
        for alias in &r.aliases {
            out.push(Line::from(Span::styled(format!("  {alias}"), Style::new().fg(theme::CYAN))));
        }
    }
    out.push(kv("Context", format!("{} tokens", short_tokens(r.window))));
    out.push(kv("Compacts at", format!("~{}", short_tokens(r.compacts_at))));
    out.push(kv("Max output", r.max_tokens.map_or("provider default".into(), |m| short_tokens(m as u64))));
    out.push(kv(
        "Price",
        match r.pricing {
            None => "not set".into(),
            Some(p) if p.prompt == 0.0 && p.completion == 0.0 => "free".into(),
            Some(p) => format!("${} in · ${} out per M", money(p.prompt), money(p.completion)),
        },
    ));
    if let Some(g) = group {
        out.push(kv("Provider", r.provider.clone()));
        out.push(kv("Models", g.has.clone()));
        if let Some(reach) = &g.reach {
            let color = if g.down { theme::YELLOW } else { theme::CYAN };
            out.push(Line::from(vec![
                Span::styled(format!("{:<12}", "Reach"), theme::faint()),
                Span::styled(reach.clone(), Style::new().fg(color)),
            ]));
        }
    }
    out.push(kv("Endpoint", host(&r.endpoint)));
    out.push(kv("Dialect", r.dialect.to_string()));
    out.push(kv("Key", r.key.clone()));
    out.push(Line::default());
    out.push(if r.current {
        let note = match target {
            Target::Local => "✓ running now",
            Target::Peer { override_set: true, .. } => "✓ active hub override",
            Target::Peer { override_set: false, .. } => "✓ peer's current model",
        };
        Line::from(Span::styled(note, Style::new().fg(theme::GREEN)))
    } else if !r.catalogued {
        Line::from(Span::styled("not in the catalog: runs on the defaults", Style::new().fg(theme::YELLOW)))
    } else {
        Line::default()
    });
    out
}

/// `openrouter.ai` out of `https://openrouter.ai/api/v1`.
fn host(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split('/').next().unwrap_or(rest).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use construct_core::config::Config;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn cfg() -> Config {
        let mut c: Config = toml::from_str(
            r#"
            model = "anthropic/claude-haiku-5.5"
            [models."anthropic/claude-haiku-5.5"]
            label = "Haiku 5.5 — fast recon"
            tags = ["fast"]
            aliases = ["haiku", "fast-haiku"]
            context_window = 200000
            max_tokens = 16000
            pricing = { prompt = 1.0, completion = 5.0 }
            [models."anthropic/claude-opus-5.5"]
            label = "Opus 5.5 — planning"
            context_window = 1000000
            [models."local/qwen"]
            base_url = "http://127.0.0.1:8080/v1"
            pricing = { prompt = 0.0, completion = 0.0 }
            "#,
        )
        .unwrap();
        c.select_model("anthropic/claude-haiku-5.5").unwrap();
        c
    }

    fn screen(width: u16, height: u16, p: &mut Picker) -> String {
        let mut t = Terminal::new(TestBackend::new(width, height)).unwrap();
        t.draw(|f| p.render(f, f.area())).unwrap();
        let b = t.backend().buffer().clone();
        (0..height)
            .map(|y| (0..width).map(|x| b[(x, y)].symbol().to_string()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_wide_terminal_shows_the_list_and_the_selected_models_limits() {
        let mut p = Picker::open(&cfg()).unwrap();
        let s = screen(120, 30, &mut p);
        for want in ["models", "search models…", "anthropic/claude-opus-5.5", "200k", "1M", "$1·5", "free", "✓"] {
            assert!(s.contains(want), "missing {want:?}\n{s}");
        }
        for want in [
            "Haiku 5.5 — fast recon",
            "fast",
            "Aliases",
            "haiku",
            "fast-haiku",
            "Context",
            "200k tokens",
            "Compacts at",
            "$1 in · $5 out per M",
            "openrouter.ai",
        ] {
            assert!(s.contains(want), "details missing {want:?}\n{s}");
        }
    }

    #[test]
    fn a_narrow_terminal_drops_the_details_but_keeps_the_list() {
        let mut p = Picker::open(&cfg()).unwrap();
        let s = screen(60, 20, &mut p);
        assert!(s.contains("anthropic/claude-opus-5.5") && !s.contains("Compacts at"), "{s}");
    }

    #[test]
    fn a_query_with_no_match_says_so_and_fits_a_tiny_terminal() {
        let mut p = Picker::open(&cfg()).unwrap();
        for c in "zzz".chars() {
            p.key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char(c),
                crossterm::event::KeyModifiers::NONE,
            ));
        }
        assert!(screen(100, 24, &mut p).contains("no model matches"));
        let _ = screen(24, 8, &mut p);
    }

    #[test]
    fn prices_drop_trailing_zeros() {
        assert_eq!((money(5.0), money(0.15), money(2.5)), ("5".into(), "0.15".into(), "2.5".into()));
        assert_eq!(host("https://openrouter.ai/api/v1"), "openrouter.ai");
        assert_eq!(host("http://127.0.0.1:8080/v1"), "127.0.0.1:8080");
    }

    #[test]
    fn peer_picker_labels_target_and_override_state() {
        let mut p =
            Picker::open_for_peer(&cfg(), "old-pc".into(), Some("anthropic/claude-opus-5.5".into()), true, "").unwrap();
        let s = screen(120, 30, &mut p);
        for want in ["Model for old-pc (hub override)", "enter set override", "✓ active hub override"] {
            assert!(s.contains(want), "missing {want:?}\n{s}");
        }
        let mut p = Picker::open_for_peer(&cfg(), "old-pc".into(), Some("anthropic/claude-opus-5.5".into()), false, "")
            .unwrap();
        let s = screen(120, 30, &mut p);
        assert!(s.contains("✓ peer's current model"), "{s}");
    }
}
