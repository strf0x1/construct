//! Line-local token colors for short, incomplete snippets. Each hunk can
//! begin inside a function, so no file reads or parser state are required.

use crate::theme;
use ratatui::style::{Color, Style};
use ratatui::text::Span;

pub(super) fn highlight(code: &str, path: &str, style: Style) -> Vec<Span<'static>> {
    let ext = path.rsplit('.').next().unwrap_or_default();
    let comment = match ext {
        "toml" | "yaml" | "yml" | "py" | "sh" | "bash" | "rb" | "zsh" => "#",
        "rs" | "js" | "jsx" | "ts" | "tsx" | "go" | "java" | "c" | "h" | "cpp" | "cs" | "swift" | "kt" | "jsonc" => {
            "//"
        }
        "sql" | "lua" => "--",
        "json" | "css" => "",
        _ => return vec![Span::styled(code.to_owned(), style)],
    };
    let mut spans = vec![];
    let mut rest = code;
    while let Some(first) = rest.chars().next() {
        let (len, color) = if !comment.is_empty() && rest.starts_with(comment) {
            (rest.len(), Some(theme::SOFT))
        } else if ext == "toml" && first == '[' && rest == code.trim_start() {
            (rest.find(']').map_or(rest.len(), |i| i + 1), Some(theme::CYAN))
        } else if matches!(first, '"' | '\'' | '`') {
            let mut escaped = false;
            let end = rest.char_indices().skip(1).find(|&(_, c)| {
                let close = !escaped && c == first;
                escaped = !escaped && c == '\\';
                close
            });
            (end.map_or(rest.len(), |(i, _)| i + 1), Some(theme::GREEN))
        } else if word(first) {
            let len = rest.find(|c| !word(c)).unwrap_or(rest.len());
            let (token, tail) = rest.split_at(len);
            (len, token_color(token, tail))
        } else {
            (first.len_utf8(), None)
        };
        let (token, tail) = rest.split_at(len);
        let st = color.map_or(style, |c| style.fg(c));
        spans.push(Span::styled(token.to_owned(), st));
        rest = tail;
    }
    spans
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn token_color(token: &str, tail: &str) -> Option<Color> {
    Some(match token {
        "true" | "false" | "null" | "None" | "nil" | "True" | "False" => theme::YELLOW,
        "fn" | "pub" | "let" | "mut" | "use" | "impl" | "struct" | "type" | "enum" | "trait" | "mod" | "match"
        | "if" | "else" | "for" | "in" | "while" | "loop" | "return" | "break" | "const" | "static" | "async"
        | "await" | "import" | "from" | "export" | "function" | "def" | "class" | "func" | "var" | "new" | "try"
        | "catch" | "throw" | "switch" | "case" | "default" => theme::ACCENT2,
        _ if token.starts_with(|c: char| c.is_ascii_digit()) => theme::YELLOW,
        _ if tail.starts_with(['(', '!']) => theme::ACCENT,
        _ if token.starts_with(char::is_uppercase) => theme::CYAN,
        _ => return None,
    })
}
