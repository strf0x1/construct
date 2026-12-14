//! A shared edit view for the transcript and inspector. Unified hunk starts
//! reset both counters. Old journal rows without offsets stay unnumbered.

mod syntax;

use crate::{markdown, theme};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

fn offsets(header: &str) -> Option<(usize, usize)> {
    fn start(range: &str, sign: char) -> Option<usize> {
        range.strip_prefix(sign)?.split(',').next()?.parse().ok()
    }
    let mut fields = header.strip_prefix("@@ ")?.split_whitespace();
    Some((start(fields.next()?, '-')?, start(fields.next()?, '+')?))
}

pub(crate) fn render(text: &str, path: &str, width: usize, inline: bool, limit: usize) -> Vec<Line<'static>> {
    let lines = text.lines().skip(1);
    let count = lines.clone().count();
    let digits = lines
        .clone()
        .filter_map(offsets)
        .map(|(a, b)| a.max(b).saturating_add(count).to_string().len())
        .max()
        .unwrap_or(0);
    let gutter = if inline { "    │" } else { "" };
    let inner = width.saturating_sub(gutter.width());
    let mut out = Vec::new();
    let mut next = None;
    let fills = theme::code_fills();
    for line in lines {
        if out.len() >= limit {
            break;
        }
        let (mark, fg, bg) = match line.chars().next() {
            Some('+') => ('+', theme::GREEN, Some(theme::ADD_BG)),
            Some('-') => ('-', theme::RED, Some(theme::REMOVE_BG)),
            Some(' ') => (' ', theme::SOFT, None),
            _ => {
                next = offsets(line);
                let style = if next.is_some() {
                    Style::new().fg(theme::lerp(theme::DIM, theme::CYAN, 0.5))
                } else {
                    theme::dim()
                };
                let label = crate::text::fit(&format!(" {line}"), inner);
                out.push(Line::from(vec![Span::styled(gutter, theme::faint()), Span::styled(label, style)]));
                continue;
            }
        };
        let number = next
            .as_mut()
            .map(|(old, new): &mut (usize, usize)| {
                let number = if mark == '-' { *old } else { *new };
                *old = old.saturating_add(usize::from(mark != '+'));
                *new = new.saturating_add(usize::from(mark != '-'));
                format!(" {number:>digits$} ")
            })
            .unwrap_or_else(|| " ".into());
        let base = bg.filter(|_| fills).map_or(Style::new(), |bg| Style::new().bg(bg));
        let code = line.strip_prefix(mark).unwrap_or(line).replace('\t', "  ");
        let gap = if digits > 0 { " " } else { "" };
        let indent = vec![
            Span::styled(gutter, theme::faint()),
            Span::styled(number, base.fg(theme::SOFT)),
            Span::styled(format!("{mark}{gap}"), base.fg(fg)),
        ];
        let hang = vec![
            Span::styled(gutter, theme::faint()),
            Span::styled(" ".repeat(indent[1].width() + indent[2].width()), base),
        ];
        let spans = if fills {
            syntax::highlight(&code, path, base.fg(crate::motion::INK))
        } else {
            vec![Span::styled(code, Style::new())]
        };
        let row_width = inner + gutter.width();
        let mut rows = markdown::wrap(spans, row_width, indent, hang);
        for row in &mut rows {
            if base.bg.is_some() {
                row.spans.push(Span::styled(" ".repeat(row_width.saturating_sub(row.width())), base));
            }
        }
        out.extend(rows.into_iter().take(limit - out.len()));
    }
    out
}
