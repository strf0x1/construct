//! A shared, stateful mini-lexer for read-only colorization: edit diffs,
//! markdown fences and the session file viewer. It is deliberately not a
//! parser. The language table lives in `lang.rs`; this file knows only the
//! mechanics of comments, strings, numbers, identifiers and shell heredocs.

mod lang;

use crate::theme;
pub(crate) use lang::Lang;
use ratatui::style::{Color, Style};
use ratatui::text::Span;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct State {
    block: Option<&'static str>,
    string: Option<&'static str>,
    heredoc: Option<String>,
}

pub(crate) fn for_path(path: &str) -> Option<&'static Lang> {
    lang::for_path(path)
}

pub(crate) fn for_label(label: &str) -> Option<&'static Lang> {
    lang::for_label(label)
}

/// One line with a fresh state, for short diff snippets.
pub(crate) fn highlight(code: &str, path: &str, base: Style) -> Vec<Span<'static>> {
    let mut state = State::default();
    line(for_path(path), code, &mut state, base)
}

/// Highlight one line, carrying block comments and multi-line strings over in
/// `state` for the next line.
pub(crate) fn line(lang: Option<&Lang>, code: &str, state: &mut State, base: Style) -> Vec<Span<'static>> {
    let Some(lang) = lang else { return vec![Span::styled(code.to_owned(), base)] };
    if let Some(marker) = state.heredoc.clone() {
        if code.trim() == marker {
            state.heredoc = None;
        }
        return vec![Span::styled(code.to_owned(), base.fg(theme::GREEN))];
    }
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut rest = code;
    let emit = |out: &mut Vec<Span<'static>>, plain: &mut String, text: &str, style: Style| {
        if !plain.is_empty() {
            out.push(Span::styled(std::mem::take(plain), base));
        }
        if !text.is_empty() {
            out.push(Span::styled(text.to_owned(), style));
        }
    };
    if lang.table_header && rest.trim_start().starts_with('[') {
        let lead = rest.len() - rest.trim_start().len();
        let (blank, after) = rest.split_at(lead);
        if !blank.is_empty() {
            out.push(Span::styled(blank.to_owned(), base));
        }
        let end = after.find(']').map_or(after.len(), |i| i + 1);
        let (head, tail) = after.split_at(end);
        out.push(Span::styled(head.to_owned(), base.fg(theme::CYAN)));
        rest = tail;
    }
    while !rest.is_empty() {
        if let Some(close) = state.block {
            if let Some(pos) = rest.find(close) {
                let end = pos + close.len();
                let (token, tail) = rest.split_at(end);
                emit(&mut out, &mut plain, token, base.fg(theme::SOFT));
                rest = tail;
                state.block = None;
            } else {
                emit(&mut out, &mut plain, rest, base.fg(theme::SOFT));
                rest = "";
            }
            continue;
        }
        if let Some(delim) = state.string {
            if let Some(end) = string_end(rest, delim) {
                let (token, tail) = rest.split_at(end);
                emit(&mut out, &mut plain, token, base.fg(theme::GREEN));
                rest = tail;
                state.string = None;
            } else {
                emit(&mut out, &mut plain, rest, base.fg(theme::GREEN));
                rest = "";
            }
            continue;
        }
        if lang.line_comments.iter().any(|c| rest.starts_with(c)) {
            emit(&mut out, &mut plain, rest, base.fg(theme::SOFT));
            break;
        }
        if let Some((open, close)) = lang.block_comment
            && rest.starts_with(open)
        {
            let (_, after) = rest.split_at(open.len());
            if let Some(pos) = after.find(close) {
                let end = open.len() + pos + close.len();
                let (token, tail) = rest.split_at(end);
                emit(&mut out, &mut plain, token, base.fg(theme::SOFT));
                rest = tail;
            } else {
                emit(&mut out, &mut plain, rest, base.fg(theme::SOFT));
                rest = "";
                state.block = Some(close);
            }
            continue;
        }
        if let Some(delim) = lang.strings.iter().find(|d| rest.starts_with(**d)).copied() {
            if delim == "'" && lang.name == "rust" && !char_literal(rest) {
                plain.push('\'');
                rest = rest.get(1..).unwrap_or_default();
                continue;
            }
            if let Some(end) = string_end(rest, delim) {
                let (token, tail) = rest.split_at(end);
                emit(&mut out, &mut plain, token, base.fg(theme::GREEN));
                rest = tail;
            } else {
                emit(&mut out, &mut plain, rest, base.fg(theme::GREEN));
                rest = "";
                state.string = Some(delim);
            }
            continue;
        }
        if lang.heredoc
            && rest.starts_with("<<")
            && let Some((marker, tail)) = heredoc(rest)
        {
            let consumed = rest.len() - tail.len();
            let (token, tail) = rest.split_at(consumed);
            emit(&mut out, &mut plain, token, base.fg(theme::GREEN));
            rest = tail;
            state.heredoc = Some(marker);
            continue;
        }
        let Some(first) = rest.chars().next() else { break };
        if first.is_ascii_digit() {
            let len = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.')).unwrap_or(rest.len());
            let (token, tail) = rest.split_at(len);
            emit(&mut out, &mut plain, token, base.fg(theme::YELLOW));
            rest = tail;
            continue;
        }
        if word(first) {
            let len = rest.find(|c: char| !word(c)).unwrap_or(rest.len());
            let (token, tail) = rest.split_at(len);
            match token_color(lang, token, tail) {
                Some(color) => emit(&mut out, &mut plain, token, base.fg(color)),
                None => plain.push_str(token),
            }
            rest = tail;
            continue;
        }
        let len = first.len_utf8();
        let (ch, tail) = rest.split_at(len);
        plain.push_str(ch);
        rest = tail;
    }
    if !plain.is_empty() {
        out.push(Span::styled(plain, base));
    }
    out
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn token_color(lang: &Lang, token: &str, tail: &str) -> Option<Color> {
    if lang::is_literal(token) {
        return Some(theme::YELLOW);
    }
    let keyword = if lang.name == "sql" {
        lang.keywords.split_whitespace().any(|k| k.eq_ignore_ascii_case(token))
    } else {
        lang.keywords.split_whitespace().any(|k| k == token)
    };
    Some(if keyword {
        theme::ACCENT2
    } else if token.starts_with(char::is_uppercase) {
        theme::CYAN
    } else if tail.starts_with(['(', '!']) {
        theme::ACCENT
    } else {
        return None;
    })
}

fn string_end(s: &str, delim: &str) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in s.char_indices().skip(delim.chars().count()) {
        if !escaped && s.get(i..).is_some_and(|r| r.starts_with(delim)) {
            return Some(i + delim.len());
        }
        escaped = c == '\\' && !escaped;
    }
    None
}

fn char_literal(rest: &str) -> bool {
    let mut it = rest.char_indices().skip(1);
    let Some((_, c)) = it.next() else { return false };
    if c == '\\' {
        return true;
    }
    matches!(it.next(), Some((_, '\'')))
}

fn heredoc(rest: &str) -> Option<(String, &str)> {
    let s = rest.strip_prefix("<<")?;
    let s = s.strip_prefix('-').unwrap_or(s).trim_start();
    let quote = s.chars().next().filter(|c| matches!(c, '\'' | '"'));
    let s = if quote.is_some() { s.get(1..)? } else { s };
    let n = s.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(s.len());
    if n == 0 {
        return None;
    }
    let marker = s.get(..n)?.to_string();
    let tail = s.get(n..)?;
    let tail = match quote {
        Some(q) => tail.strip_prefix(q).unwrap_or(tail),
        None => tail,
    };
    Some((marker, tail))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(spans: &[Span]) -> String {
        spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn color(spans: &[Span], needle: &str) -> Option<Color> {
        spans.iter().find(|s| s.content.contains(needle)).and_then(|s| s.style.fg)
    }

    #[test]
    fn detects_languages_by_path_and_fence_label() {
        assert_eq!(for_path("src/main.rs").map(|l| l.name), Some("rust"));
        assert_eq!(for_path("README.MD").map(|l| l.name), Some("markup"));
        assert_eq!(for_path("Makefile").map(|l| l.name), Some("markup"));
        assert_eq!(for_path("script.sh").map(|l| l.name), Some("shell"));
        assert_eq!(for_path("note.unknown"), None);
        assert_eq!(for_label("Rust").map(|l| l.name), Some("rust"));
        assert_eq!(for_label("py").map(|l| l.name), Some("python"));
        assert_eq!(for_label("text").map(|l| l.name), None);
    }

    #[test]
    fn tokens_get_theme_colors_and_unknown_text_stays_base() {
        let base = Style::new().fg(theme::SOFT);
        let spans = highlight("pub fn main() { let x = \"str\"; // hi", "a.rs", base);
        assert_eq!(color(&spans, "pub"), Some(theme::ACCENT2));
        assert_eq!(color(&spans, "main"), Some(theme::ACCENT));
        assert_eq!(color(&spans, "\"str\""), Some(theme::GREEN));
        assert_eq!(color(&spans, "// hi"), Some(theme::SOFT));
        assert_eq!(text(&spans), "pub fn main() { let x = \"str\"; // hi");
    }

    #[test]
    fn block_comments_and_multiline_strings_carry_state() {
        let lang = for_path("a.rs");
        let mut st = State::default();
        let base = Style::new();
        let one = line(lang, "let x = 1; /* open", &mut st, base);
        assert_eq!(color(&one, "/* open"), Some(theme::SOFT));
        assert!(st.block.is_some());
        let two = line(lang, "still comment", &mut st, base);
        assert_eq!(color(&two, "still"), Some(theme::SOFT));
        assert!(st.block.is_some());
        let three = line(lang, "end */ let y = 2;", &mut st, base);
        assert_eq!(color(&three, "end */"), Some(theme::SOFT));
        assert_eq!(color(&three, "let"), Some(theme::ACCENT2));
        assert!(st.block.is_none());

        let py = for_path("a.py");
        let mut st = State::default();
        let one = line(py, "s = \"\"\"hello", &mut st, base);
        assert_eq!(color(&one, "\"\"\"hello"), Some(theme::GREEN));
        let two = line(py, "world\"\"\" + x", &mut st, base);
        assert_eq!(color(&two, "world\"\"\""), Some(theme::GREEN));
        assert!(st.string.is_none());
    }

    #[test]
    fn shell_heredocs_are_string_colored_until_the_marker() {
        let sh = for_path("run.sh");
        let mut st = State::default();
        let base = Style::new();
        let one = line(sh, "cat <<EOF > out", &mut st, base);
        assert!(st.heredoc.as_deref() == Some("EOF"));
        assert_eq!(color(&one, "<<EOF"), Some(theme::GREEN));
        let two = line(sh, "echo hi", &mut st, base);
        assert_eq!(color(&two, "echo hi"), Some(theme::GREEN));
        let three = line(sh, "EOF", &mut st, base);
        assert_eq!(color(&three, "EOF"), Some(theme::GREEN));
        assert!(st.heredoc.is_none());
    }

    #[test]
    fn single_letters_are_not_literals_just_because_a_literal_contains_them() {
        let spans = highlight("let a = b;", "a.rs", Style::new());
        assert!(spans.iter().all(|s| s.style.fg != Some(theme::YELLOW)));
        assert_eq!(color(&spans, "let"), Some(theme::ACCENT2));
    }

    #[test]
    fn rust_lifetimes_are_not_char_literals() {
        let spans = highlight("fn f<'a>(x: &'a str) {}", "a.rs", Style::new());
        assert_eq!(text(&spans), "fn f<'a>(x: &'a str) {}");
        assert_eq!(color(&spans, "fn"), Some(theme::ACCENT2));
        assert_ne!(color(&spans, "'a"), Some(theme::GREEN));
    }
}
