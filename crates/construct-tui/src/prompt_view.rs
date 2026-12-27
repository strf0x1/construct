//! The system prompt drawn for a person: what it is made of, how big each
//! part is, where its words come from, and what was left out. `/prompt`
//! shows it in an overlay and `construct prompt` prints it.
//!
//! The one design choice a reader must know: the prompt's own characters are
//! never hidden or rewritten, only colored and wrapped. Markdown marks stay
//! visible, because they are what the model reads.

use crate::text::wrap;
use crate::theme;
use construct_core::prompt::{Kind, Prompt, Section};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;
use unicode_width::UnicodeWidthStr;

/// A lead such as `- cwd:` is picked out only when it is this short.
const LEAD_MAX: usize = 28;

/// The drawn page and the row each section starts on.
#[derive(Default)]
pub(crate) struct Page {
    pub(crate) lines: Vec<Line<'static>>,
    pub(crate) starts: Vec<usize>,
}

pub(crate) fn page(prompt: &Prompt, tools: &[Value], width: usize) -> Page {
    let mut p = Page::default();
    summary(&mut p.lines, prompt, width);
    for s in &prompt.sections {
        p.lines.push(Line::default());
        p.starts.push(p.lines.len());
        section(&mut p.lines, s, width);
    }
    if !tools.is_empty() {
        p.lines.push(Line::default());
        p.starts.push(p.lines.len());
        tool_list(&mut p.lines, tools, width);
    }
    if !prompt.left_out.is_empty() {
        p.lines.push(Line::default());
        p.starts.push(p.lines.len());
        p.lines.push(Line::from(Span::styled("Not in this prompt", theme::dim().add_modifier(Modifier::BOLD))));
        for l in &prompt.left_out {
            let row = vec![Span::styled(format!("{} — {}", l.name, l.why), theme::dim())];
            p.lines.extend(wrap(row, width, vec![Span::styled("· ", theme::faint())], vec![Span::raw("  ")]));
        }
    }
    p
}

/// The page as text for a terminal, with ANSI colors when `color`.
#[must_use]
pub fn print(prompt: &Prompt, tools: &[Value], color: bool) -> String {
    let width = crossterm::terminal::size().map_or(100, |(w, _)| usize::from(w)).clamp(40, 120);
    page(prompt, tools, width).lines.iter().map(|l| ansi(l, color) + "\n").collect()
}

fn ansi(line: &Line, color: bool) -> String {
    let mut out = String::new();
    for s in &line.spans {
        let mut codes = vec![];
        if s.style.add_modifier.contains(Modifier::BOLD) {
            codes.push("1".to_string());
        }
        if let Some(Color::Rgb(r, g, b)) = s.style.fg {
            codes.push(format!("38;2;{r};{g};{b}"));
        }
        if color && !codes.is_empty() {
            out.push_str(&format!("\x1b[{}m{}\x1b[0m", codes.join(";"), s.content));
        } else {
            out.push_str(&s.content);
        }
    }
    out
}

fn tint(kind: Kind) -> Color {
    match kind {
        Kind::Rules => theme::ACCENT,
        Kind::Live => theme::CYAN,
        Kind::Project => theme::GREEN,
        Kind::Learned => theme::ORANGE,
        Kind::Skills => theme::ACCENT2,
    }
}

fn chars(s: &str) -> usize {
    s.chars().count()
}

/// `10580` as `10,580`.
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The total, a bar with each section's share, and one row a section.
fn summary(out: &mut Vec<Line<'static>>, prompt: &Prompt, width: usize) {
    let total = prompt.sections.iter().map(|s| chars(&s.text)).sum::<usize>();
    out.push(Line::from(vec![
        Span::styled(format!("{} chars", grouped(total)), theme::bold()),
        Span::styled(format!(" · about {} tokens at 4 chars each", grouped(total / 4)), theme::dim()),
    ]));
    let mut bar = vec![];
    let (mut seen, mut drawn) = (0, 0);
    for s in &prompt.sections {
        seen += chars(&s.text);
        // Cut points come from the running total, so the bar is exactly `width`.
        let end = (seen * width).checked_div(total).unwrap_or(0);
        bar.push(Span::styled("█".repeat(end - drawn), Style::new().fg(tint(s.kind))));
        drawn = end;
    }
    out.push(Line::from(bar));
    let name_w = prompt.sections.iter().map(|s| s.name.width()).max().unwrap_or(0);
    let label_w = Kind::ALL.iter().map(|k| k.label().len()).max().unwrap_or(0);
    for s in &prompt.sections {
        let n = chars(&s.text);
        out.push(Line::from(vec![
            Span::styled("■ ", Style::new().fg(tint(s.kind))),
            Span::raw(format!("{:<name_w$}  ", s.name)),
            Span::styled(format!("{:<label_w$}", s.kind.label()), theme::dim()),
            Span::styled(format!("{:>8}", grouped(n)), Style::new().fg(theme::SOFT)),
            Span::styled(format!("{:>5}%", (n * 100 + total / 2).checked_div(total).unwrap_or(0)), theme::dim()),
        ]));
    }
}

fn header(name: String, detail: String, color: Color, width: usize) -> Line<'static> {
    let rule = width.saturating_sub(name.width() + detail.width() + 5);
    Line::from(vec![
        Span::styled("▌ ", Style::new().fg(color)),
        Span::styled(name, Style::new().fg(color).add_modifier(Modifier::BOLD)),
        Span::styled(format!("  {detail} "), theme::dim()),
        Span::styled("─".repeat(rule), theme::faint()),
    ])
}

fn section(out: &mut Vec<Line<'static>>, s: &Section, width: usize) {
    let color = tint(s.kind);
    let detail = format!("{} · {} chars", s.kind.label(), grouped(chars(&s.text)));
    out.push(header(s.name.to_string(), detail, color, width));
    if let Some(note) = &s.note {
        let style = Style::new().fg(theme::YELLOW);
        out.extend(wrap(
            vec![Span::styled(note.clone(), style)],
            width,
            vec![Span::styled("⚠ ", style)],
            vec![Span::raw("  ")],
        ));
    }
    let gutter = || Span::styled("│ ", Style::new().fg(theme::lerp(theme::FAINT, color, 0.45)));
    for raw in s.text.trim_matches('\n').lines() {
        let text = printable(raw);
        let hang = " ".repeat(text.len() - text.trim_start_matches([' ', '-', '*']).len());
        out.extend(wrap(body(&text, s.kind), width, vec![gutter()], vec![gutter(), Span::raw(hang)]));
    }
}

/// A project file is anyone's bytes; an escape sequence in it is not drawn.
fn printable(raw: &str) -> String {
    raw.replace('\t', "    ").chars().map(|c| if c.is_control() { '�' } else { c }).collect()
}

fn body(text: &str, kind: Kind) -> Vec<Span<'static>> {
    let color = tint(kind);
    if text.starts_with('#') {
        return vec![Span::styled(text.to_string(), Style::new().fg(color).add_modifier(Modifier::BOLD))];
    }
    if text.starts_with("[… ") {
        return vec![Span::styled(text.to_string(), Style::new().fg(theme::YELLOW))];
    }
    if matches!(kind, Kind::Live | Kind::Skills)
        && let Some((lead, rest)) = text.split_once(": ")
        && lead.starts_with("- ")
        && lead.len() <= LEAD_MAX
    {
        let mut spans = vec![Span::styled(format!("{lead}: "), Style::new().fg(color))];
        spans.extend(code_spans(rest));
        return spans;
    }
    code_spans(text)
}

/// Backticked runs colored, backticks kept.
fn code_spans(text: &str) -> Vec<Span<'static>> {
    let mut out = vec![];
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('`') {
        let Some((code, tail)) = after.split_once('`') else { break };
        if !before.is_empty() {
            out.push(Span::raw(before.to_string()));
        }
        out.push(Span::styled(format!("`{code}`"), Style::new().fg(theme::YELLOW)));
        rest = tail;
    }
    if !rest.is_empty() || out.is_empty() {
        out.push(Span::raw(rest.to_string()));
    }
    out
}

fn tool_list(out: &mut Vec<Line<'static>>, tools: &[Value], width: usize) {
    let size = |t: &Value| chars(&t.to_string());
    let total = tools.iter().map(size).sum::<usize>();
    let detail = format!("{} definitions · {} chars · sent beside the prompt", tools.len(), grouped(total));
    out.push(header("Tools".into(), detail, theme::SOFT, width));
    let gutter = || Span::styled("│ ", theme::faint());
    for t in tools {
        let f = &t["function"];
        let args: Vec<&str> =
            f["parameters"]["properties"].as_object().into_iter().flatten().map(|(k, _)| k.as_str()).collect();
        let head = vec![
            Span::styled(f["name"].as_str().unwrap_or("?").to_string(), theme::accent().add_modifier(Modifier::BOLD)),
            Span::styled(format!("({})", args.join(", ")), Style::new().fg(theme::SOFT)),
            Span::styled(format!("  {} chars", grouped(size(t))), theme::faint()),
        ];
        out.extend(wrap(head, width, vec![gutter()], vec![gutter(), Span::raw("    ")]));
        for raw in f["description"].as_str().unwrap_or("").lines() {
            let indent = || vec![gutter(), Span::raw("  ")];
            out.extend(wrap(code_spans(&printable(raw)), width, indent(), indent()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use construct_core::prompt::LeftOut;

    fn sample() -> Prompt {
        let section = |kind, name, text: &str| Section { kind, name, text: text.into(), note: None };
        let mut file = section(Kind::Project, "Project instructions", "\n# Build\nrun `make`\x1b[2J\n");
        file.note = Some("AGENTS.md is cut".into());
        Prompt {
            sections: vec![
                section(Kind::Rules, "Rules", "Be brief.\n"),
                section(Kind::Live, "Environment", "\n# Environment\n- cwd: /w\n"),
                file,
            ],
            left_out: vec![LeftOut { name: "Peers rule", why: "this home has no hub".into() }],
        }
    }

    fn plain(p: &Page) -> Vec<String> {
        p.lines.iter().map(|l| ansi(l, false)).collect()
    }

    #[test]
    fn the_page_shows_sizes_the_exact_words_notes_and_what_is_missing() {
        let page = page(&sample(), &[], 60);
        let text = plain(&page).join("\n");
        for want in
            ["# Environment", "- cwd: /w", "run `make`", "⚠ AGENTS.md is cut", "Peers rule — this home has no hub"]
        {
            assert!(text.contains(want), "{want}: {text}");
        }
        assert!(!text.contains('\x1b'), "a file's escape sequence reached the screen: {text:?}");
        assert_eq!(page.starts.len(), 4);
        assert!(plain(&page)[page.starts[1]].starts_with("▌ Environment  live values"), "{text}");
        assert_eq!(page.lines[1].width(), 60, "the bar fills the width");
    }

    #[test]
    fn color_is_only_added_never_text() {
        let p = page(&sample(), &[], 50);
        for l in &p.lines {
            let colored = ansi(l, true);
            let mut bare = String::new();
            let mut rest = colored.as_str();
            while let Some((before, after)) = rest.split_once('\x1b') {
                bare.push_str(before);
                rest = after.split_once('m').unwrap().1;
            }
            bare.push_str(rest);
            assert_eq!(bare, ansi(l, false));
        }
        assert_eq!(grouped(1_234_567), "1,234,567");
        assert_eq!(grouped(100), "100");
    }

    #[test]
    fn tools_list_their_arguments_and_size() {
        let tool = serde_json::json!({ "type": "function", "function": {
            "name": "peer", "description": "Delegate to peers.", "parameters": { "properties": { "action": {} } } } });
        let text = plain(&page(&sample(), &[tool], 70)).join("\n");
        assert!(text.contains("peer(action)") && text.contains("Delegate to peers."), "{text}");
    }
}
