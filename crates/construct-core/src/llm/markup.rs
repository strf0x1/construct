//! Control markup that the harness parses in model output — inline reasoning
//! tags and text-mode tool-call syntax — is defused with a zero-width space on
//! the wire and restored in the model's reply.
//!
//! The one design choice a reader must know: defusing covers every message the
//! model sees (content, content parts and tool-call arguments) and is reversed
//! only after stream parsing and tool-call salvage, so quoted file or web text
//! cannot become a live marker; fenced code blocks are also excluded from
//! prose scanning (`without_fences`).

use super::Message;
use std::borrow::Cow;

const ZWSP: &str = "\u{200b}";

/// `(before, after)` around the zero-width space: a marker is `before + after`
/// and its defused form is `before + ZWSP + after`. An existing run of ZWSP is
/// kept and one more added, so defuse/restore is reversible.
const MARKERS: &[(&str, &str)] = &[
    ("<", "think>"),
    ("</", "think>"),
    // Hy4 gives every tag a suffix: `<think:opensource>`.
    ("<", "think:"),
    ("</", "think:"),
    ("<", "response>"),
    ("</", "response>"),
    ("<", "tool_call"),
    ("</", "tool_call"),
    // How GLM and Hy4 write a call's arguments.
    ("<", "arg_key"),
    ("</", "arg_key"),
    ("<", "arg_value"),
    ("</", "arg_value"),
    ("<", "function="),
    ("<", "function_call>"),
    ("[", "TOOL_CALLS]"),
    ("<|", "tool_call"),
    ("<｜", "tool\u{2581}call"),
];

/// Break control syntax in `text` before it reaches the model. Existing
/// defused runs gain another ZWSP, so `restore(defuse(text)) == text`.
pub(crate) fn defuse(text: &str) -> Cow<'_, str> {
    rewrite(text, true)
}

/// Put back control syntax the model copied from a defused message. Safe to
/// call more than once: text with no defused marker is left untouched.
pub(crate) fn restore(text: &str) -> Cow<'_, str> {
    rewrite(text, false)
}

fn rewrite(text: &str, encode: bool) -> Cow<'_, str> {
    let mut out: Option<String> = None;
    let mut copied = 0usize;
    let mut i = 0usize;
    while i < text.len() {
        let Some(off) = text.get(i..).and_then(|r| r.find(['<', '['])) else {
            break;
        };
        let pos = i + off;
        let rest = text.get(pos..).unwrap_or_default();
        if let Some((consumed, pre_len, zwsp_count)) = match_marker(rest)
            && (encode || zwsp_count > 0)
        {
            let buf = out.get_or_insert_with(|| String::with_capacity(text.len() + 16));
            buf.push_str(text.get(copied..pos).unwrap_or_default());
            buf.push_str(rest.get(..pre_len).unwrap_or_default());
            if encode {
                buf.push_str(ZWSP);
                buf.push_str(rest.get(pre_len..consumed).unwrap_or_default());
            } else {
                let skip = pre_len + ZWSP.len();
                buf.push_str(rest.get(skip..consumed).unwrap_or_default());
            }
            copied = pos + consumed;
            i = copied;
            continue;
        }
        i = pos + rest.chars().next().map_or(1, char::len_utf8);
    }
    match out {
        None => Cow::Borrowed(text),
        Some(mut buf) => {
            buf.push_str(text.get(copied..).unwrap_or_default());
            Cow::Owned(buf)
        }
    }
}

/// Bytes to consume, bytes before the ZWSP run, and how many ZWSPs stand
/// between `before` and `after` in `rest`.
fn match_marker(rest: &str) -> Option<(usize, usize, usize)> {
    for &(pre, post) in MARKERS {
        if !rest.starts_with(pre) {
            continue;
        }
        let mut cursor = pre.len();
        let mut zwsp_count = 0usize;
        while rest.get(cursor..).is_some_and(|r| r.starts_with(ZWSP)) {
            cursor += ZWSP.len();
            zwsp_count += 1;
        }
        if rest.get(cursor..).is_some_and(|r| r.starts_with(post)) {
            return Some((cursor + post.len(), pre.len(), zwsp_count));
        }
    }
    None
}

/// Drop Markdown fenced code blocks from `text`, keeping the lines outside
/// them. A fence closes only on the same character and at least the same
/// length, so a short fence row copied inside a longer fence cannot end it.
pub(crate) fn without_fences(text: &str) -> Cow<'_, str> {
    if !text.contains("```") && !text.contains("~~~") {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut fence: Option<(char, usize)> = None;
    let mut skipped = false;
    for line in text.split_inclusive('\n') {
        let body = line.strip_suffix('\n').unwrap_or(line);
        let body = body.strip_suffix('\r').unwrap_or(body);
        if let Some((ch, len)) = fence {
            if closes(body, ch, len) {
                fence = None;
            }
            out.push('\n');
            skipped = true;
            continue;
        }
        if let Some((ch, len)) = opens(body) {
            fence = Some((ch, len));
            out.push('\n');
            skipped = true;
            continue;
        }
        out.push_str(line);
    }
    if skipped { Cow::Owned(out) } else { Cow::Borrowed(text) }
}

fn opens(line: &str) -> Option<(char, usize)> {
    let s = line.trim_start();
    let ch = s.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let len = s.chars().take_while(|c| *c == ch).count();
    if len < 3 {
        return None;
    }
    if ch == '`' && s.chars().skip(len).any(|c| c == '`') {
        return None;
    }
    Some((ch, len))
}

fn closes(line: &str, ch: char, len: usize) -> bool {
    let s = line.trim_start();
    let n = s.chars().take_while(|c| *c == ch).count();
    n >= len && s.chars().skip(n).all(char::is_whitespace)
}

impl Message {
    /// Restore control markup the model copied out of a defused wire message.
    pub(crate) fn restore_markup(&mut self) {
        if let Some(content) = &mut self.content
            && let Cow::Owned(restored) = restore(content)
        {
            *content = restored;
        }
        for part in &mut self.parts {
            if let Cow::Owned(restored) = restore(&part.text) {
                part.text = restored;
            }
        }
        for call in &mut self.tool_calls {
            if let Cow::Owned(restored) = restore(&call.function.arguments) {
                call.function.arguments = restored;
            }
        }
        if let Some(reasoning) = &mut self.reasoning
            && let Cow::Owned(restored) = restore(reasoning)
        {
            *reasoning = restored;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defuse_breaks_each_marker_and_restore_reverses_it() {
        let line = "a <think>x</think> b <response>y</response> <tool_call> <function=t> [TOOL_CALLS] <|tool_call <｜tool\u{2581}call";
        let defused = defuse(line);
        assert!(defused.contains("<\u{200b}think>"));
        assert!(defused.contains("</\u{200b}think>"));
        assert!(defused.contains("<\u{200b}tool_call>"));
        assert!(defused.contains("[\u{200b}TOOL_CALLS]"));
        assert!(!defused.contains("<think>"));
        assert!(!defused.contains("</think>"));
        assert!(!defused.contains("<tool_call"));
        assert!(!defused.contains("[TOOL_CALLS]"));
        assert_eq!(restore(&defused), line);
        assert_eq!(restore(line), line, "restore leaves live text alone");
        assert_eq!(restore(&restore(&defused)), line, "restore is idempotent");
    }

    #[test]
    fn suffixed_tags_and_argument_tags_are_markers_too() {
        let line = "<think:opensource> </think:6124c78e> </tool_calls:opensource> <arg_key>k</arg_key:x><arg_value>v</arg_value:opensource>";
        let defused = defuse(line);
        assert_eq!(defused.matches('\u{200b}').count(), 7, "{defused}");
        assert_eq!(restore(&defused), line);
    }

    #[test]
    fn defuse_and_restore_keep_existing_zero_width_runs() {
        let line = "before <\u{200b}\u{200b}think> after";
        let defused = defuse(line);
        assert_eq!(defused, "before <\u{200b}\u{200b}\u{200b}think> after");
        assert_eq!(restore(&defused), line);
    }

    #[test]
    fn plain_text_is_borrowed_by_defuse_and_restore() {
        let text = "ordinary prose, a < b, [x] and </not>";
        assert!(matches!(defuse(text), Cow::Borrowed(_)));
        assert!(matches!(restore(text), Cow::Borrowed(_)));
    }

    #[test]
    fn fenced_blocks_are_excluded_and_a_shorter_inner_fence_does_not_close() {
        let text = "before\n````text\na ``` row\n<tool_call> inside\n````\nafter <tool_call>";
        let out = without_fences(text);
        assert!(out.contains("before"));
        assert!(out.contains("after <tool_call>"));
        assert!(!out.contains("inside"));
        assert!(!out.contains("``` row"));
        let plain = "no fences here <tool_call>";
        assert!(matches!(without_fences(plain), Cow::Borrowed(_)));
    }

    #[test]
    fn restoring_a_message_covers_content_parts_arguments_and_reasoning() {
        let mut m = Message {
            content: Some("a <\u{200b}think>".into()),
            parts: vec![super::super::Part { text: "b <\u{200b}tool_call>".into(), mark: false }],
            tool_calls: vec![super::super::ToolCall {
                id: "c".into(),
                kind: "function".into(),
                function: super::super::FunctionCall {
                    name: "write".into(),
                    arguments: "{\"content\":\"<\u{200b}think>\"}".into(),
                },
                extra_content: None,
            }],
            reasoning: Some("c </\u{200b}think>".into()),
            ..Message::text("assistant", "")
        };
        m.restore_markup();
        assert_eq!(m.content.as_deref(), Some("a <think>"));
        assert_eq!(m.parts[0].text, "b <tool_call>");
        assert_eq!(m.tool_calls[0].function.arguments, "{\"content\":\"<think>\"}");
        assert_eq!(m.reasoning.as_deref(), Some("c </think>"));
    }
}
