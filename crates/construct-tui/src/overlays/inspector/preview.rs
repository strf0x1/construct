//! Formatting the selected call's output, diff, child calls, or pretty-printed
//! raw arguments for the Tool Inspector's preview pane.

use super::{Item, Kind, Status};
use crate::theme;
use construct_core::tools::OutputKind;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

pub(super) const BRIGHT: Color = Color::Rgb(235, 238, 255);

pub(super) fn status_icon(it: &Item) -> (&'static str, Color) {
    if it.is_reasoning() {
        return ("✻", theme::ACCENT2);
    }
    match it.status {
        Status::Running => ("◐", theme::YELLOW),
        Status::Ok => ("✓", theme::GREEN),
        Status::Err => ("✗", theme::RED),
    }
}

pub(super) fn fmt_ms(ms: u64) -> String {
    if ms >= 1000 { format!("{:.1}s", ms as f32 / 1000.0) } else { format!("{ms}ms") }
}

pub(super) fn format_preview(item: &Item, show_args: bool) -> Vec<Line<'static>> {
    let (icon, icon_col) = status_icon(item);
    let mut head = vec![
        Span::styled(format!("{icon} "), Style::new().fg(icon_col)),
        Span::styled(item.title().to_string(), Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD)),
    ];
    let detail = item.detail();
    if !detail.is_empty() {
        head.push(Span::raw(" "));
        head.push(Span::styled(detail, theme::dim()));
    }
    if let Kind::Tool { diff: Some((add, rem)), .. } = &item.kind {
        head.push(Span::styled(format!(" +{add}"), Style::new().fg(theme::GREEN)));
        head.push(Span::styled(format!(" −{rem}"), Style::new().fg(theme::RED)));
    }
    head.push(Span::styled(format!("  {}", fmt_ms(item.ms)), theme::faint()));
    if item.pinned {
        head.push(Span::styled("  ◈ pinned", Style::new().fg(theme::ACCENT2)));
    }

    let mut out = vec![Line::from(head), Line::default()];

    if show_args {
        for l in item.pretty_args().lines() {
            out.push(Line::from(Span::styled(l.to_string(), Style::new().fg(theme::CYAN))));
        }
        return out;
    }

    if let Kind::Tool { children, .. } = &item.kind
        && !children.is_empty()
    {
        for (idx, c) in children.iter().enumerate() {
            let branch = if idx + 1 == children.len() { "└ " } else { "├ " };
            let (ci, cc) = match c.status {
                Status::Running => ("◐", theme::YELLOW),
                Status::Ok => ("✓", theme::GREEN),
                Status::Err => ("✗", theme::RED),
            };
            out.push(Line::from(vec![
                Span::styled(branch, theme::faint()),
                Span::styled(format!("{ci} "), Style::new().fg(cc)),
                Span::styled(c.title.clone(), Style::new().fg(theme::ACCENT)),
                Span::raw(" "),
                Span::styled(c.detail.clone(), theme::dim()),
                Span::styled(format!(" {}", fmt_ms(c.ms)), theme::faint()),
            ]));
        }
        if !item.output.is_empty() {
            out.push(Line::default());
        }
    }

    if item.output.is_empty() {
        out.push(Line::from(Span::styled("(no output)", theme::faint())));
        return out;
    }

    match &item.kind {
        Kind::Tool { out: OutputKind::Diff, .. } => {
            for l in item.output.lines() {
                let st = if l.starts_with('+') && !l.starts_with("+++") {
                    Style::new().fg(theme::GREEN)
                } else if l.starts_with('-') && !l.starts_with("---") {
                    Style::new().fg(theme::RED)
                } else {
                    theme::dim()
                };
                out.push(Line::from(Span::styled(l.replace('\t', "  "), st)));
            }
        }
        Kind::Reasoning => {
            let st = Style::new().fg(theme::DIM).add_modifier(Modifier::ITALIC);
            for l in item.output.lines() {
                out.push(Line::from(Span::styled(l.to_string(), st)));
            }
        }
        _ => {
            for l in item.output.lines() {
                let st = if item.status == Status::Err {
                    Style::new().fg(theme::RED)
                } else if l.trim_start().starts_with("test result: ok") {
                    Style::new().fg(theme::GREEN)
                } else {
                    Style::new().fg(BRIGHT)
                };
                out.push(Line::from(Span::styled(l.replace('\t', "  "), st)));
            }
        }
    }
    out
}
