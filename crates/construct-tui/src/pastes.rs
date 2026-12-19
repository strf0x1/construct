//! Pasted blocks: a large bracketed paste becomes a numbered chip in the
//! composer and transcript while the full text rides the prompt.
//!
//! The design choice: the composer's input stays one string, with a block
//! referenced by a private-use marker (`\u{E000}N\u{E001}`). Editing treats
//! the marker as one unit, rendering draws it as `(#N)`, and submitting swaps
//! every marker for its block's text before the model sees it.

use crate::theme;
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

const OPEN: char = '\u{E000}';
const CLOSE: char = '\u{E001}';
/// A paste at least this long, or this many lines, becomes a block.
const COMPACT_CHARS: usize = 400;
const COMPACT_LINES: usize = 5;

/// The full text of one pasted block. `id` is stable while the draft lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Block {
    pub id: usize,
    pub text: String,
}

impl Block {
    pub(crate) fn lines(&self) -> usize {
        self.text.lines().count().max(1)
    }

    pub(crate) fn chars(&self) -> usize {
        self.text.chars().count()
    }

    pub(crate) fn summary(&self) -> String {
        let lines = self.lines();
        format!("{lines} line{} · {} chars", if lines == 1 { "" } else { "s" }, self.chars())
    }
}

/// A marker in `input`, as byte offsets around its block id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Token {
    pub start: usize,
    pub end: usize,
    pub id: usize,
}

/// Whether a paste is large enough to hide behind a chip. Private-use marker
/// characters in the paste force a block so they can never be parsed as one.
pub(crate) fn should_compact(s: &str) -> bool {
    s.chars().count() >= COMPACT_CHARS
        || s.split('\n').count() >= COMPACT_LINES
        || s.contains(OPEN)
        || s.contains(CLOSE)
}

/// The marker stored in the composer input for block `id`.
pub(crate) fn token(id: usize) -> String {
    let mut out = String::with_capacity(12);
    out.push(OPEN);
    out.push_str(&id.to_string());
    out.push(CLOSE);
    out
}

/// How a block is shown in the input and transcript.
pub(crate) fn label(id: usize) -> String {
    format!("(#{id})")
}

/// The marker starting at byte offset `at`, if there is one.
pub(crate) fn at(s: &str, at: usize) -> Option<Token> {
    let rest = s.get(at..)?.strip_prefix(OPEN)?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let id = rest.get(..digits)?.parse().ok()?;
    if !rest.get(digits..)?.starts_with(CLOSE) {
        return None;
    }
    Some(Token { start: at, end: at + OPEN.len_utf8() + digits + CLOSE.len_utf8(), id })
}

/// The marker ending at byte offset `end`, if there is one.
pub(crate) fn ending_at(s: &str, end: usize) -> Option<Token> {
    s.get(..end)?;
    let close = end.checked_sub(CLOSE.len_utf8())?;
    if !s.get(close..end)?.starts_with(CLOSE) {
        return None;
    }
    let before = s.get(..close)?;
    let digits = before.bytes().rev().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let start = close.checked_sub(digits + OPEN.len_utf8())?;
    if !s.get(start..close)?.starts_with(OPEN) {
        return None;
    }
    let id = s.get(close - digits..close)?.parse().ok()?;
    Some(Token { start, end, id })
}

/// Replace every marker with its block's full text. A marker with no block
/// left falls back to its visible label, never to control characters.
pub(crate) fn expand(input: &str, blocks: &[Block]) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if let Some(t) = at(input, i) {
            match blocks.iter().find(|b| b.id == t.id) {
                Some(b) => out.push_str(&b.text),
                None => out.push_str(&label(t.id)),
            }
            i = t.end;
        } else if let Some(c) = input.get(i..).and_then(|r| r.chars().next()) {
            out.push(c);
            i += c.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// The chip style shared by the composer and the transcript user block.
pub(crate) fn chip_style() -> Style {
    Style::new().fg(theme::ACCENT).bg(theme::CHIP_BG).add_modifier(Modifier::BOLD)
}

/// Text split into plain runs (`style`) and `(#N)` chips.
pub(crate) fn spans(text: &str, style: Style) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut i = 0;
    while i < text.len() {
        if let Some(t) = at(text, i) {
            if !plain.is_empty() {
                out.push(Span::styled(std::mem::take(&mut plain), style));
            }
            out.push(Span::styled(label(t.id), chip_style()));
            i = t.end;
        } else if let Some(c) = text.get(i..).and_then(|r| r.chars().next()) {
            plain.push(c);
            i += c.len_utf8();
        } else {
            break;
        }
    }
    if !plain.is_empty() {
        out.push(Span::styled(plain, style));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_round_trip_and_expand_to_the_block_text() {
        let block = Block { id: 2, text: "pasted\ntext".into() };
        let input = format!("before {} after", token(2));
        assert_eq!(at(&input, 7), Some(Token { start: 7, end: 7 + token(2).len(), id: 2 }));
        let t = ending_at(&input, 7 + token(2).len()).unwrap();
        assert_eq!(t.id, 2);
        assert_eq!(expand(&input, std::slice::from_ref(&block)), "before pasted\ntext after");
        assert_eq!(label(2), "(#2)");
    }

    #[test]
    fn a_missing_block_expands_to_its_label_not_control_characters() {
        assert_eq!(expand(&format!("x{}y", token(9)), &[]), "x(#9)y");
    }

    #[test]
    fn small_pastes_stay_text_and_large_ones_compact() {
        assert!(!should_compact("one\ntwo\nthree"));
        assert!(should_compact(&"x".repeat(COMPACT_CHARS)));
        assert!(should_compact("1\n2\n3\n4\n5"));
        assert!(should_compact(&format!("a{}b", OPEN)));
    }
}
