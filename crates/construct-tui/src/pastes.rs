//! Pasted attachments: a large paste or a clipboard image becomes a numbered
//! colored block in the composer and transcript while the full content rides
//! the prompt, with the same number shown to the model in place.
//!
//! The design choice: the composer's input stays one string, with an
//! attachment referenced by a private-use marker (`\u{E000}N\u{E001}`).
//! Editing treats the marker as one unit, rendering draws it as a filled
//! palette block `#N`, and submitting swaps each marker for its full text (or
//! an image marker plus its bytes) so the model sees the number in prompt
//! order.

use crate::theme;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

const OPEN: char = '\u{E000}';
const CLOSE: char = '\u{E001}';
/// A paste at least this long, or this many lines, becomes a block.
const COMPACT_CHARS: usize = 400;
const COMPACT_LINES: usize = 5;
/// The established palette, cycled by attachment number for distinct blocks.
const CHIP_COLORS: [Color; 6] =
    [theme::ACCENT, theme::ACCENT2, theme::CYAN, theme::GREEN, theme::YELLOW, theme::ORANGE];

/// One attachment: a large pasted text block or a clipboard image. `id` is
/// stable while the draft lives and is the number shown to the user and model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Attachment {
    Text { id: usize, text: String },
    Image { id: usize, mime: String, bytes: Vec<u8> },
}

impl Attachment {
    pub(crate) fn id(&self) -> usize {
        match self {
            Self::Text { id, .. } | Self::Image { id, .. } => *id,
        }
    }

    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Self::Text { .. } => "pasted text",
            Self::Image { .. } => "image",
        }
    }

    pub(crate) fn detail(&self) -> String {
        match self {
            Self::Text { text, .. } => {
                let lines = text.lines().count().max(1);
                format!("{lines} line{} · {} chars", if lines == 1 { "" } else { "s" }, text.chars().count())
            }
            Self::Image { mime, bytes, .. } => {
                let kind = mime.strip_prefix("image/").unwrap_or(mime).to_ascii_uppercase();
                let n = bytes.len();
                let size = if n < 1024 {
                    format!("{n} B")
                } else if n < 1024 * 1024 {
                    format!("{:.1} KB", n as f64 / 1024.0)
                } else {
                    format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
                };
                format!("{kind} · {size}")
            }
        }
    }
}

/// A marker in `input`, as byte offsets around its attachment id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Token {
    pub start: usize,
    pub end: usize,
    pub id: usize,
}

/// Whether a paste is large enough to hide behind a block. Private-use marker
/// characters in the paste force a block so they can never be parsed as one.
pub(crate) fn should_compact(s: &str) -> bool {
    s.chars().count() >= COMPACT_CHARS
        || s.split('\n').count() >= COMPACT_LINES
        || s.contains(OPEN)
        || s.contains(CLOSE)
}

/// The marker stored in the composer input for attachment `id`.
pub(crate) fn token(id: usize) -> String {
    let mut out = String::with_capacity(12);
    out.push(OPEN);
    out.push_str(&id.to_string());
    out.push(CLOSE);
    out
}

/// How an attachment block is drawn in the input and transcript.
pub(crate) fn label(id: usize) -> String {
    format!("#{id}")
}

/// The fill for attachment `id`, cycling the established palette.
pub(crate) fn chip_bg(id: usize) -> Color {
    let at = id.saturating_sub(1) % CHIP_COLORS.len();
    CHIP_COLORS.get(at).copied().unwrap_or(theme::ACCENT)
}

/// High-contrast bold text on the attachment's palette fill.
pub(crate) fn chip_style(id: usize) -> Style {
    Style::new().fg(theme::INK).bg(chip_bg(id)).add_modifier(Modifier::BOLD)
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

/// The model-facing prompt: each text block becomes a numbered attachment in
/// place, each image becomes a numbered marker in place and its bytes in the
/// order the markers appear.
pub(crate) struct Expanded {
    pub text: String,
    pub images: Vec<(String, Vec<u8>)>,
}

pub(crate) fn expand(input: &str, blocks: &[Attachment]) -> Expanded {
    let mut text = String::with_capacity(input.len());
    let mut images = vec![];
    let mut i = 0;
    while i < input.len() {
        if let Some(t) = at(input, i) {
            match blocks.iter().find(|b| b.id() == t.id) {
                Some(Attachment::Text { id, text: body }) => {
                    text.push_str(&format!("[Attachment #{id}: pasted text]\n{body}\n[/Attachment #{id}]"));
                }
                Some(Attachment::Image { id, mime, bytes }) => {
                    text.push_str(&format!("[Attachment #{id}: image]"));
                    images.push((mime.clone(), bytes.clone()));
                }
                None => text.push_str(&format!("#{}", t.id)),
            }
            i = t.end;
        } else if let Some(c) = input.get(i..).and_then(|r| r.chars().next()) {
            text.push(c);
            i += c.len_utf8();
        } else {
            break;
        }
    }
    Expanded { text, images }
}

/// Text split into plain runs (`style`) and filled `#N` blocks.
pub(crate) fn spans(text: &str, style: Style) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let mut i = 0;
    while i < text.len() {
        if let Some(t) = at(text, i) {
            if !plain.is_empty() {
                out.push(Span::styled(std::mem::take(&mut plain), style));
            }
            out.push(Span::styled(label(t.id), chip_style(t.id)));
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

    fn text(id: usize, body: &str) -> Attachment {
        Attachment::Text { id, text: body.into() }
    }

    #[test]
    fn markers_round_trip_and_expand_to_numbered_attachments_in_order() {
        let blocks = vec![text(1, "first\nbody"), text(2, "second body")];
        let input = format!("see {} then {}", token(1), token(2));
        let t = ending_at(&input, 4 + token(1).len()).unwrap();
        assert_eq!(t.id, 1);
        let out = expand(&input, &blocks);
        assert_eq!(
            out.text,
            "see [Attachment #1: pasted text]\nfirst\nbody\n[/Attachment #1] then [Attachment #2: pasted text]\nsecond body\n[/Attachment #2]"
        );
        assert!(out.images.is_empty());
        assert_eq!(label(2), "#2");
    }

    #[test]
    fn an_image_marker_keeps_its_number_and_images_follow_prompt_order() {
        let a = Attachment::Image { id: 1, mime: "image/png".into(), bytes: vec![1] };
        let b = Attachment::Image { id: 2, mime: "image/png".into(), bytes: vec![2] };
        let input = format!("second {} first {}", token(2), token(1));
        let out = expand(&input, &[a, b]);
        assert_eq!(out.text, "second [Attachment #2: image] first [Attachment #1: image]");
        assert_eq!(out.images, vec![("image/png".to_string(), vec![2]), ("image/png".to_string(), vec![1])]);
    }

    #[test]
    fn a_missing_attachment_expands_to_its_number_not_control_characters() {
        assert_eq!(expand(&format!("x{}y", token(9)), &[]).text, "x#9y");
    }

    #[test]
    fn small_pastes_stay_text_and_large_ones_compact() {
        assert!(!should_compact("one\ntwo\nthree"));
        assert!(should_compact(&"x".repeat(COMPACT_CHARS)));
        assert!(should_compact("1\n2\n3\n4\n5"));
        assert!(should_compact(&format!("a{}b", OPEN)));
    }

    #[test]
    fn attachment_blocks_cycle_distinct_palette_fills_with_readable_ink() {
        let fills: Vec<_> = (1..=CHIP_COLORS.len()).map(chip_bg).collect();
        let mut sorted = fills.clone();
        sorted.sort_by_key(|c| format!("{c:?}"));
        sorted.dedup();
        assert_eq!(sorted.len(), CHIP_COLORS.len(), "palette fills must all differ");
        fn lum(c: Color) -> f64 {
            let Color::Rgb(r, g, b) = c else { return 0.0 };
            let f = |v: u8| {
                let x = v as f64 / 255.0;
                if x <= 0.03928 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b)
        }
        let ink = lum(theme::INK);
        for c in fills {
            let l = lum(c);
            let ratio = (l.max(ink) + 0.05) / (l.min(ink) + 0.05);
            assert!(ratio >= 4.5, "{c:?} vs ink contrast {ratio:.2}");
        }
    }
}
