//! Bounded, scrollable, anti-spoofing masked password dialog for
//! `Request::Sudo` (#519, ADR 0091).
//!
//! The design choice: render inside the bottom permission panel without
//! clearing the transcript above, cap height so conversation context stays
//! visible and the password input stays pinned at every terminal size, escape
//! every control sequence and bidi/hidden Unicode character, and show an
//! explicit `rows A–B/N · ↑/↓ to scroll` overflow indicator instead of ever
//! truncating command arguments with unscrollable `...`.

use crate::text::wrap;
use crate::theme;
use construct_core::permission::SudoAsk;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph};
use std::cell::Cell;
use unicode_width::UnicodeWidthStr;

mod peer;
pub(crate) use peer::render as render_peer;

const BADGE_FG: Color = Color::Rgb(26, 27, 38);

/// True for invisible, zero-width, bidi-override, or tag Unicode characters
/// that can visually reorder or hide parts of displayed command arguments.
fn is_hidden_or_bidi(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{034F}'
            | '\u{061C}'
            | '\u{115F}'
            | '\u{1160}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{3164}'
            | '\u{FEFF}'
            | '\u{FFA0}'
            | '\u{E0000}'..='\u{E007F}'
    )
}

/// Escape ANSI/control sequences, `\r`, `\n`, `\t`, and hidden/bidi Unicode
/// characters so a command argument cannot overwrite or disguise itself.
pub(crate) fn sanitize_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() {
            for e in c.escape_default() {
                out.push(e);
            }
        } else if is_hidden_or_bidi(c) {
            for e in c.escape_unicode() {
                out.push(e);
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Format one `argv` element unambiguously for display: sanitize first, then
/// single-quote when empty, whitespace-bearing, or modified by sanitization.
pub(super) fn format_arg(raw: &str) -> String {
    let clean = sanitize_text(raw);
    if clean.is_empty() {
        return "''".into();
    }
    let needs_quote = clean != raw
        || clean.chars().any(|c| {
            c.is_whitespace()
                || matches!(
                    c,
                    '\'' | '"'
                        | '\\'
                        | '$'
                        | '`'
                        | ';'
                        | '&'
                        | '|'
                        | '<'
                        | '>'
                        | '('
                        | ')'
                        | '*'
                        | '?'
                        | '['
                        | ']'
                        | '#'
                )
        });
    if needs_quote { format!("'{}'", clean.replace('\'', "'\\''")) } else { clean }
}

fn wrapped(text: &str, style: Style, w: usize, mark: Span<'static>) -> Vec<Line<'static>> {
    let hang = Span::raw(" ".repeat(mark.content.width()));
    wrap(vec![Span::styled(text.to_string(), style)], w, vec![mark], vec![hang])
}

fn body_lines(s: &SudoAsk, w: usize) -> Vec<Line<'static>> {
    let strong = Style::new().fg(Color::Rgb(235, 238, 255)).add_modifier(Modifier::BOLD);
    let mut lines = Vec::new();

    let user = s.target_user.as_deref().map(sanitize_text).unwrap_or_else(|| "root".into());
    let target = match s.target_group.as_deref() {
        Some(g) => format!("{user} (group {})", sanitize_text(g)),
        None => user,
    };
    lines.extend(wrapped(
        &target,
        Style::new().fg(theme::YELLOW).add_modifier(Modifier::BOLD),
        w,
        Span::styled("  user  ", theme::dim()),
    ));

    let cwd = sanitize_text(&s.cwd);
    lines.extend(wrapped(&cwd, theme::dim(), w, Span::styled("  cwd   ", theme::dim())));

    let mut full = String::from("sudo");
    for arg in &s.argv {
        full.push(' ');
        full.push_str(&format_arg(arg));
    }
    let mark = Span::styled("  $ ", Style::new().fg(theme::CYAN).add_modifier(Modifier::BOLD));
    lines.extend(wrapped(&full, strong.fg(theme::CYAN), w, mark));
    lines
}

fn password_line(secret_len: usize, w: usize) -> Line<'static> {
    let label = "  Password: ";
    let prefix_w = label.width();
    let max_bullets = w.saturating_sub(prefix_w + 2);
    let masked = if secret_len <= max_bullets {
        "•".repeat(secret_len)
    } else if max_bullets > 1 {
        format!("…{}", "•".repeat(max_bullets - 1))
    } else {
        "•".repeat(max_bullets)
    };
    let mut spans = vec![
        Span::styled(label, Style::new().fg(theme::CYAN).add_modifier(Modifier::BOLD)),
        Span::styled(masked, Style::new().fg(Color::Rgb(235, 238, 255)).add_modifier(Modifier::BOLD)),
        Span::styled("█", Style::new().fg(theme::ORANGE)),
    ];
    if secret_len == 0 {
        let hint = "  (type password, Enter to confirm)";
        if prefix_w + 1 + hint.width() <= w {
            spans.push(Span::styled(hint, theme::faint()));
        }
    }
    Line::from(spans)
}

const LOCAL_INTRO: &str = "Host sudo outside the sandbox (-k; password is never stored):";

pub(super) fn lay_out(
    s: &SudoAsk,
    secret_len: usize,
    scroll: usize,
    scroll_limit: &Cell<usize>,
    w: usize,
    max_inner: usize,
) -> Vec<Line<'static>> {
    lay_out_with(s, secret_len, scroll, scroll_limit, w, max_inner, LOCAL_INTRO)
}

pub(super) fn lay_out_with(
    s: &SudoAsk,
    secret_len: usize,
    scroll: usize,
    scroll_limit: &Cell<usize>,
    w: usize,
    max_inner: usize,
    intro: &str,
) -> Vec<Line<'static>> {
    let mut header = vec![Line::default()];
    header.extend(wrapped(intro, theme::dim(), w, Span::raw("")));
    if let Some(notice) = &s.notice {
        let msg = format!("{} (attempt {}/{})", sanitize_text(notice), s.attempt, s.max_attempts);
        header.extend(wrapped(
            &msg,
            Style::new().fg(theme::RED).add_modifier(Modifier::BOLD),
            w,
            Span::styled("  ✗ ", Style::new().fg(theme::RED).add_modifier(Modifier::BOLD)),
        ));
    }
    header.push(Line::default());

    let footer = vec![
        Line::default(),
        password_line(secret_len, w),
        Line::from(Span::styled("  Enter to authenticate · Esc to deny", theme::dim())),
    ];

    let fixed = header.len() + footer.len();
    let remaining = max_inner.saturating_sub(fixed);
    let body = body_lines(s, w);

    let mut out = header;
    if body.len() <= remaining {
        scroll_limit.set(0);
        out.extend(body);
    } else {
        let viewport = remaining.saturating_sub(1).max(1);
        let limit = body.len().saturating_sub(viewport);
        scroll_limit.set(limit);
        let start = scroll.min(limit);
        let end = (start + viewport).min(body.len());
        let total = body.len();
        out.extend(body.into_iter().skip(start).take(viewport));
        out.push(Line::from(Span::styled(
            format!("  rows {}–{end}/{total} · ↑/↓ to scroll", start + 1),
            Style::new().fg(theme::YELLOW),
        )));
    }
    out.extend(footer);
    out
}

/// Panel height including borders, capped to keep transcript context visible above.
pub(super) fn height(
    s: &SudoAsk,
    secret_len: usize,
    scroll: usize,
    scroll_limit: &Cell<usize>,
    width: u16,
    max: u16,
) -> u16 {
    let cap = if max >= 14 { (max * 2 / 3).max(14).min(max) } else { max };
    let inner = lay_out(
        s,
        secret_len,
        scroll,
        scroll_limit,
        (width as usize).saturating_sub(4),
        cap.saturating_sub(2) as usize,
    );
    (inner.len() as u16 + 2).min(cap)
}

#[expect(clippy::too_many_arguments, reason = "internal panel renderer mirroring ask::draw")]
pub(super) fn render(
    s: &SudoAsk,
    secret_len: usize,
    scroll: usize,
    scroll_limit: &Cell<usize>,
    f: &mut Frame,
    area: Rect,
    waiting: usize,
    phase: f32,
) {
    let edge = theme::pulse(phase, theme::ORANGE, theme::YELLOW);
    let badge = Span::styled(" ⚠ SUDO ", Style::new().fg(BADGE_FG).bg(edge).add_modifier(Modifier::BOLD));
    let title = Line::from(vec![badge, Span::raw(" ")]);
    let hint = " ↑↓ scroll · enter confirm · esc deny ";
    let mut block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(edge))
        .padding(Padding::horizontal(1))
        .title_top(title)
        .title_bottom(Line::from(Span::styled(hint, theme::dim())));
    if waiting > 0 {
        block = block.title_bottom(
            Line::from(Span::styled(format!(" +{waiting} waiting "), Style::new().fg(theme::YELLOW))).right_aligned(),
        );
    }
    let inner = block.inner(area);
    f.render_widget(Clear, area);
    f.render_widget(block, area);
    let lines = lay_out(s, secret_len, scroll, scroll_limit, inner.width as usize, inner.height as usize);
    f.render_widget(Paragraph::new(lines), inner);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(argv: &[&str]) -> SudoAsk {
        SudoAsk {
            argv: argv.iter().map(|a| (*a).to_string()).collect(),
            command: argv.iter().map(|a| (*a).to_string()).collect(),
            target_user: None,
            target_group: None,
            cwd: "/home/alice/project".into(),
            attempt: 1,
            max_attempts: 3,
            notice: None,
        }
    }

    fn text(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect()
    }

    #[test]
    fn sanitizes_ansi_carriage_return_newlines_and_bidi_hidden_chars() {
        let raw = "safe\r\x1b[2Krm -rf /\nfake\t\u{202e}txt\u{2067}\u{200b}\u{feff}\u{e0001}";
        let clean = sanitize_text(raw);
        assert!(!clean.contains('\r') && !clean.contains('\n') && !clean.contains('\x1b'), "{clean}");
        assert!(!clean.contains('\u{202e}') && !clean.contains('\u{200b}') && !clean.contains('\u{e0001}'), "{clean}");
        assert!(clean.contains("\\r"), "{clean}");
        assert!(clean.contains("\\u{1b}[2K"), "{clean}");
        assert!(clean.contains("\\n"), "{clean}");
        assert!(clean.contains("\\u{202e}"), "{clean}");
        assert!(clean.contains("\\u{2067}"), "{clean}");
        assert!(clean.contains("\\u{200b}"), "{clean}");
        assert!(clean.contains("\\u{feff}"), "{clean}");
        assert!(clean.contains("\\u{e0001}"), "{clean}");
    }

    #[test]
    fn long_command_shows_scroll_indicator_keeps_password_pinned_and_scrolls_to_end() {
        let mut s = sample(&["sh", "-c", &format!("{} FINAL_TAIL_TOKEN", "echo step && ".repeat(40))]);
        s.target_user = Some("www-data".into());
        let limit = Cell::new(0);
        let top = text(&lay_out(&s, 6, 0, &limit, 60, 14));
        assert!(top.len() <= 14, "{top:#?}");
        assert!(limit.get() > 0, "expected overflow");
        assert!(top.iter().any(|r| r.contains("www-data")), "{top:#?}");
        assert!(top.iter().any(|r| r.contains("rows 1–") && r.contains("↑/↓ to scroll")), "{top:#?}");
        assert!(top.iter().any(|r| r.contains("Password: ••••••")), "{top:#?}");
        assert!(!top.iter().any(|r| r.contains("FINAL_TAIL_TOKEN")), "{top:#?}");

        let bottom = text(&lay_out(&s, 6, limit.get(), &limit, 60, 14));
        assert!(bottom.iter().any(|r| r.contains("FINAL_TAIL_TOKEN")), "{bottom:#?}");
        assert!(bottom.iter().any(|r| r.contains("Password: ••••••")), "{bottom:#?}");
    }

    #[test]
    fn retry_notice_and_masked_input_render_cleanly() {
        let mut s = sample(&["id"]);
        s.attempt = 2;
        s.notice = Some("Incorrect password — try again".into());
        let limit = Cell::new(0);
        let rows = text(&lay_out(&s, 4, 0, &limit, 80, 18));
        assert!(rows.iter().any(|r| r.contains("Incorrect password — try again (attempt 2/3)")), "{rows:#?}");
        assert!(rows.iter().any(|r| r.contains("Password: ••••")), "{rows:#?}");
        assert_eq!(limit.get(), 0);
    }
}
