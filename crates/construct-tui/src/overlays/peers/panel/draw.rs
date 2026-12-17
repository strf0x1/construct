//! Rendering the peer join/question popup: distinct cyan/lavender breathing
//! border, peer badge, the question in a scrollable block, and the choices
//! pinned at the bottom — the selected label as a filled bar, its keys as a
//! compact legend — however long the question is (#515).

use super::super::types::{PeerRow, clean};
use super::{Item, choices};
use crate::overlays::choice_bar;
use crate::text::wrap;
use crate::theme;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph};
use std::cell::Cell;

const BADGE_FG: Color = Color::Rgb(26, 27, 38);

/// The item's content: every line to read about it, in order. The popup shows
/// these as one scrollable block; nothing here is cut.
fn content(item: &Item, w: usize, now: u64) -> Vec<Line<'static>> {
    let strong = Style::new().fg(Color::Rgb(235, 238, 255)).add_modifier(Modifier::BOLD);
    let mut out = vec![];
    let from = |p: &PeerRow| p.remote.clone().unwrap_or_else(|| "an unknown address".into());
    match item {
        Item::Join(p) => {
            out.push(Line::from(Span::styled(format!("{} wants to join this hub", p.id), strong)));
            out.push(Line::from(Span::styled(format!("from {}", from(p)), theme::dim())));
            out.push(Line::default());
            out.push(Line::from(vec![
                Span::styled("code  ", theme::dim()),
                Span::styled(
                    p.code.clone().unwrap_or_default(),
                    Style::new().fg(theme::YELLOW).add_modifier(Modifier::BOLD),
                ),
            ]));
            let check = "the peer prints its code too: approve only if they match";
            out.extend(wrap(vec![Span::styled(check, theme::dim())], w, vec![], vec![]));
            if let Some(t) = p.expires {
                out.push(Line::default());
                let left = t.saturating_sub(now);
                out.push(Line::from(Span::styled(
                    format!("expires in {}m {:02}s", left / 60, left % 60),
                    theme::faint(),
                )));
            }
        }
        Item::Sudo(_) => {}
        Item::Ask(p, n) => {
            let intro = format!("{} asks, about its own machine ({}):", p.id, from(p));
            out.extend(wrap(vec![Span::styled(intro, theme::dim())], w, vec![], vec![]));
            out.push(Line::default());
            let mark = Span::styled("  ▸ ", Style::new().fg(theme::CYAN));
            let title = clean(&p.questions[*n].title);
            for para in title.lines() {
                out.extend(wrap(
                    vec![Span::styled(para.to_string(), strong.fg(theme::CYAN))],
                    w,
                    vec![mark.clone()],
                    vec![Span::raw("    ")],
                ));
            }
        }
    }
    out
}

/// The choices as a compact legend: `[y] once  [s] session  …`, wrapped.
fn legend(item: &Item, w: usize) -> Vec<Line<'static>> {
    let mut spans: Vec<Span<'static>> = vec![];
    for (i, c) in choices(item).into_iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("   "));
        }
        if let Some(k) = c.key {
            spans.push(Span::styled(format!("[{k}] "), theme::dim()));
        }
        spans.push(Span::styled(c.option.clone(), Style::new().fg(c.color)));
    }
    wrap(spans, w, vec![], vec![])
}

/// The popup's rows for a popup `w` columns wide inside `rows` tall: the item
/// in a scrollable window, then the pinned choices. Returns the far the
/// content can scroll, for the popup to remember. The chrome is measured
/// first — spacer, indicator (reserved even when not needed), detail, legend —
/// so the choices stay on screen however long the question is (#515).
fn layout(item: &Item, selected: usize, scroll: usize, w: usize, rows: usize, now: u64) -> (Vec<Line<'static>>, usize) {
    let content = content(item, w, now);
    let opts = choices(item);
    let detail = match opts.get(selected.min(opts.len().saturating_sub(1))) {
        Some(c) => choice_bar(&c.text, c.color, w),
        None => vec![],
    };
    let legend = legend(item, w);
    // The rows that are always there: spacer, detail bar, legend. The
    // indicator joins them only once the content does not fit, so the window
    // it leaves is exact: reserving it up front would push the last content
    // row out of the very popup sized around it (#515).
    let chrome = 1 + detail.len() + legend.len();
    let budget = rows.saturating_sub(chrome);
    let count = content.len();
    let (window, indicator) = if count <= budget { (count, 0) } else { (budget.saturating_sub(1), 1) };
    let limit = count.saturating_sub(window);
    let start = scroll.min(limit);
    let end = (start + window).min(count);
    let mut lines = vec![Line::default()];
    lines.extend(content.iter().skip(start).take(end.saturating_sub(start)).cloned());
    if indicator > 0 {
        lines.push(Line::from(Span::styled(
            format!("  rows {}-{end}/{count} · ↑↓ scroll · pgup/pgdn · home/end", start + 1),
            theme::dim(),
        )));
    }
    lines.extend(detail);
    lines.extend(legend);
    (lines, limit)
}

/// What the popup remembers between draws: which choice is selected, and how
/// far the question is scrolled (and how far it can go).
pub(super) struct View<'a> {
    pub(super) selected: usize,
    pub(super) scroll: usize,
    pub(super) scroll_limit: &'a Cell<usize>,
    pub(super) secret_len: usize,
}

pub(super) fn render_item(
    f: &mut Frame,
    area: Rect,
    item: &Item,
    view: &View,
    ready: bool,
    phase: f32,
    now: u64,
) -> Rect {
    if let Item::Sudo(p) = item
        && let Some(sudo) = &p.sudo
    {
        return crate::overlays::ask::sudo::render_peer(
            f,
            area,
            &p.id,
            &sudo.ask,
            view.secret_len,
            view.scroll,
            view.scroll_limit,
            phase,
            ready,
        );
    }
    let width = area.width.saturating_sub(4).min(76);
    let inner_w = width.saturating_sub(4) as usize;
    let (lines, limit) = layout(item, view.selected, view.scroll, inner_w, area.height.saturating_sub(2) as usize, now);
    view.scroll_limit.set(limit);
    let height = (lines.len() as u16 + 2).min(area.height);
    let at = Rect::new(area.x + (area.width - width) / 2, area.y + (area.height - height) / 2, width, height);
    let edge = theme::pulse(phase, theme::CYAN, theme::ACCENT2);
    let (what, id) = match item {
        Item::Join(p) => ("JOIN", &p.id),
        Item::Ask(p, _) => ("PEER", &p.id),
        Item::Sudo(p) => ("SUDO", &p.id),
    };
    let badge =
        Span::styled(format!(" ⇄ {what} · {id} "), Style::new().fg(BADGE_FG).bg(edge).add_modifier(Modifier::BOLD));
    let hint = if ready { " ←→ select · enter confirm · esc later " } else { " … " };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(edge))
        .padding(Padding::horizontal(1))
        .title_top(Line::from(vec![badge, Span::raw(" ")]))
        .title_bottom(Line::from(Span::styled(hint, theme::dim())));
    let inner = block.inner(at);
    f.render_widget(Clear, at);
    f.render_widget(block, at);
    f.render_widget(Paragraph::new(lines), inner);
    at
}

#[cfg(test)]
mod tests {
    use super::super::super::types::{Question, Standing, test_row as row};
    use super::*;
    use unicode_width::UnicodeWidthStr;

    fn text(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect()
    }

    fn layout_for(item: &Item, selected: usize, scroll: usize, w: usize, rows: usize, now: u64) -> Vec<String> {
        text(&layout(item, selected, scroll, w, rows, now).0)
    }

    #[test]
    fn always_says_whose_config_it_is_saved_to() {
        let mut p = row("old-pc", Standing::Pinned);
        let opts = ["once", "session", "always", "deny"].map(|o| (o.to_string(), format!("peer says {o}")));
        p.questions = vec![Question { title: "read /etc/shadow\x1b[2J".into(), options: opts.to_vec() }];
        let rows = layout_for(&Item::Ask(p.clone(), 0), 0, 0, 60, 18, 0);
        assert!(rows.iter().any(|r| r.contains("old-pc asks, about its own machine (10.0.0.5:5000)")), "{rows:#?}");
        assert!(rows.iter().any(|r| r.contains("read /etc/shadow\\u{1b}[2J")), "escaped: {rows:#?}");
        assert!(rows.iter().any(|r| r.contains("❯ Allow once on old-pc")), "{rows:#?}");
        assert!(rows.iter().all(|r| r.width() <= 60), "{rows:#?}");
        let rows = layout_for(&Item::Ask(p, 0), 2, 0, 60, 18, 0);
        assert!(rows.iter().any(|r| r.contains("❯ Always allow · saved to old-pc's config")), "{rows:#?}");
    }

    #[test]
    fn a_long_folder_choice_wraps_instead_of_being_cut() {
        let mut p = row("old-pc", Standing::Pinned);
        let folder = format!("/very/long/{}", "directory/".repeat(10));
        let opts = vec![("folder-always".to_string(), format!("Always allow {folder}"))];
        p.questions = vec![Question { title: "read".into(), options: opts }];
        let rows = layout_for(&Item::Ask(p, 0), 0, 0, 50, 18, 0);
        let joined: String = rows.concat().split_whitespace().collect();
        assert!(joined.contains(&folder) && joined.contains("savedtoold-pc'sconfig"), "{rows:#?}");
        assert!(rows.iter().all(|r| r.width() <= 50), "{rows:#?}");
    }

    #[test]
    fn a_join_shows_its_code_and_countdown() {
        let p = PeerRow { code: Some("K7M-4QP".into()), expires: Some(400), ..row("old-pc", Standing::Pending) };
        let rows = layout_for(&Item::Join(p), 1, 0, 60, 18, 109);
        assert!(rows.iter().any(|r| r == "code  K7M-4QP"), "{rows:#?}");
        assert!(rows.iter().any(|r| r == "expires in 4m 51s"), "{rows:#?}");
        assert!(rows.iter().any(|r| r.starts_with(" ❯ Deny")), "{rows:#?}");
    }

    /// The popup is sized around its content: re-laying out at the popup's
    /// own height is a fixed point — a question that fits stays whole, with
    /// no indicator and nothing pushed out (#515).
    #[test]
    fn a_question_that_fits_is_whole_at_the_popups_own_height() {
        let mut p = row("old-pc", Standing::Pinned);
        let opts = ["once", "deny"].map(|o| (o.to_string(), format!("peer says {o}")));
        p.questions = vec![Question { title: "read /etc/shadow".into(), options: opts.to_vec() }];
        let item = Item::Ask(p, 0);
        let (first, limit) = layout(&item, 0, 0, 60, 18, 0);
        assert_eq!(limit, 0, "a short question does not scroll");
        let rows = text(&first);
        assert!(!rows.iter().any(|r| r.contains("rows 1-")), "no indicator when it fits: {rows:#?}");
        assert!(rows.iter().any(|r| r.contains("read /etc/shadow")), "{rows:#?}");
        // render_item sizes the popup at the row count it just laid out.
        let rows = text(&layout(&item, 0, 0, 60, rows.len(), 0).0);
        assert!(rows.iter().any(|r| r.contains("read /etc/shadow")), "{rows:#?}");
        assert!(!rows.iter().any(|r| r.contains("rows 1-")), "{rows:#?}");
    }

    #[test]
    fn a_long_question_scrolls_with_the_choices_pinned() {
        let mut p = row("old-pc", Standing::Pinned);
        let opts = ["once", "session", "deny"].map(|o| (o.to_string(), format!("peer says {o}")));
        p.questions = vec![Question {
            title: format!("run flagged command: {}", (0..200).map(|i| format!("cmd{i}; ")).collect::<String>()),
            options: opts.to_vec(),
        }];
        let item = Item::Ask(p, 0);
        let (first, limit) = layout(&item, 0, 0, 60, 18, 0);
        let first = text(&first);
        assert!(limit > 0, "the long question must scroll");
        assert!(first.len() <= 18, "{} rows", first.len());
        assert!(first.iter().any(|r| r.contains("rows 1-")), "{first:#?}");
        assert!(first.last().is_some_and(|r| r.contains("deny")), "{first:#?}");
        let (last, _) = layout(&item, 0, limit, 60, 18, 0);
        let last = text(&last);
        assert!(last.iter().any(|r| r.contains("cmd199;")), "{last:#?}");
        assert!(last.iter().any(|r| r.contains("❯ Allow once on old-pc")), "{last:#?}");
        assert!(last.last().is_some_and(|r| r.contains("deny")), "{last:#?}");
        assert!(last.len() <= 18, "{} rows", last.len());
    }
}
