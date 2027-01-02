//! Tolerant JSON argument repair for tool calls emitted by local or quirky
//! OpenAI-compatible servers.
//!
//! The one design choice a reader must know: exact valid JSON passes straight
//! through untouched; repairs only fire on parse failure (or a double-encoded
//! JSON object string) and only succeed when the repaired result is a JSON
//! object, failing closed to the original parse error otherwise. A repair can
//! close a call the model never finished, so whoever runs one must first know
//! the reply was not cut off (`agent::cutoff`, ADR 0107).

use serde_json::{Value, json};
use std::borrow::Cow;
use std::fmt::Write as _;

/// Which repair rescued a malformed tool-argument payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepairKind {
    /// Arguments arrived as a JSON-encoded string containing a JSON object.
    UnwrappedString,
    /// Arguments were wrapped in markdown code fences (` ```json ... ``` `).
    FenceStripped,
    /// Arguments needed string control escaping, trailing-comma removal, or
    /// bracket/quote balancing.
    Balanced,
    /// A string was still open at the end, so the rest of its text is missing:
    /// fit to show or send back, never to run (ADR 0110).
    OpenString,
}

impl RepairKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnwrappedString => "unwrapped_string",
            Self::FenceStripped => "fence_stripped",
            Self::Balanced => "balanced",
            Self::OpenString => "open_string",
        }
    }
}

/// Parse tool call arguments, repairing common local-model quirks before
/// falling back to the original `serde_json` error.
pub fn parse_args(raw: &str) -> Result<(Value, Option<RepairKind>), serde_json::Error> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok((json!({}), None));
    }
    let first_err = match serde_json::from_str::<Value>(s) {
        Ok(v) => {
            if let Some(unwrapped) = unwrap_encoded_object(&v) {
                return Ok((unwrapped, Some(RepairKind::UnwrappedString)));
            }
            return Ok((v, None));
        }
        Err(e) => e,
    };
    let s2 = strip_markdown_fence(s);
    if s2 != s
        && let Ok(v) = serde_json::from_str::<Value>(s2)
    {
        if let Some(obj) = unwrap_encoded_object(&v) {
            return Ok((obj, Some(RepairKind::FenceStripped)));
        }
        if v.is_object() {
            return Ok((v, Some(RepairKind::FenceStripped)));
        }
    }
    let (fixed, open) = close_and_clean(s2);
    let kind = if open { RepairKind::OpenString } else { RepairKind::Balanced };
    if fixed != s2
        && let Ok(v) = serde_json::from_str::<Value>(&fixed)
    {
        if let Some(obj) = unwrap_encoded_object(&v) {
            return Ok((obj, Some(kind)));
        }
        if v.is_object() {
            return Ok((v, Some(kind)));
        }
    }
    Err(first_err)
}

/// The refusal for arguments that end inside a string (ADR 0110).
const OPEN_STRING: &str = "not run: this call's arguments stop in the middle of a string, so part of the text is missing. Resend the call. If the text holds tags like the ones tool calls are written in, those may have ended it early: write that part another way.";

/// `parse_args` for a call about to run, or what to tell the model instead.
pub fn runnable(raw: &str) -> Result<(Value, Option<RepairKind>), String> {
    match parse_args(raw) {
        Ok((_, Some(RepairKind::OpenString))) => Err(OPEN_STRING.into()),
        Ok(parsed) => Ok(parsed),
        Err(e) => Err(format!("arguments are not valid JSON ({e}); resend the call")),
    }
}

/// `raw` as a JSON object, for the request that sends the call back: some
/// servers parse every earlier call to render the chat template, and one bad
/// string then fails each request of the session (ADR 0107). Valid arguments
/// are returned as they came; ones past repair become `{}`.
pub fn wire_args(raw: &str) -> Cow<'_, str> {
    if raw.trim_start().starts_with('{') && serde_json::from_str::<serde::de::IgnoredAny>(raw).is_ok() {
        return Cow::Borrowed(raw);
    }
    match parse_args(raw) {
        Ok((v, _)) if v.is_object() => Cow::Owned(v.to_string()),
        _ => Cow::Borrowed("{}"),
    }
}

fn strip_markdown_fence(s: &str) -> &str {
    let trimmed = s.trim();
    let without_open = if let Some(rest) = trimmed.strip_prefix("```") {
        if let Some((info, after_nl)) = rest.split_once('\n') {
            let info = info.trim();
            if info.is_empty() || info.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')) {
                after_nl
            } else {
                rest
            }
        } else if let Some(after) = rest.strip_prefix("json").or_else(|| rest.strip_prefix("JSON")) {
            after
        } else {
            rest
        }
    } else {
        trimmed
    };
    let without_open = without_open.trim();
    without_open.strip_suffix("```").unwrap_or(without_open).trim()
}

fn unwrap_encoded_object(value: &Value) -> Option<Value> {
    let mut current = value.clone();
    let mut unwrapped = false;
    for _ in 0..2 {
        let Value::String(inner) = current else {
            break;
        };
        let inner_trimmed = inner.trim();
        if !(inner_trimmed.starts_with('{') || inner_trimmed.starts_with("```")) {
            return None;
        }
        let s2 = strip_markdown_fence(inner_trimmed);
        let parsed =
            serde_json::from_str::<Value>(s2).or_else(|_| serde_json::from_str::<Value>(&close_and_clean(s2).0));
        match parsed {
            Ok(next) => {
                current = next;
                unwrapped = true;
            }
            Err(_) => return None,
        }
    }
    (unwrapped && current.is_object()).then_some(current)
}

/// Repair unescaped control characters inside strings, trailing commas,
/// stray closing delimiters, and unclosed strings/brackets. Also whether a
/// string was still open at the end.
fn close_and_clean(s: &str) -> (String, bool) {
    let mut out = String::with_capacity(s.len() + 8);
    let mut stack: Vec<char> = Vec::new();
    let mut in_str = false;
    let mut esc = false;
    for c in s.chars() {
        if in_str {
            if esc {
                out.push(c);
                esc = false;
            } else if c == '\\' {
                out.push(c);
                esc = true;
            } else if c == '"' {
                out.push(c);
                in_str = false;
            } else if c == '\n' {
                out.push_str("\\n");
            } else if c == '\r' {
                out.push_str("\\r");
            } else if c == '\t' {
                out.push_str("\\t");
            } else if (c as u32) < 0x20 {
                let _ = write!(out, "\\u{:04x}", c as u32);
            } else {
                out.push(c);
            }
            continue;
        }
        match c {
            '"' => {
                in_str = true;
                out.push(c);
            }
            '{' => {
                stack.push('}');
                out.push(c);
            }
            '[' => {
                stack.push(']');
                out.push(c);
            }
            '}' | ']' => {
                trim_trailing_comma(&mut out);
                if stack.last().copied() == Some(c) {
                    stack.pop();
                    out.push(c);
                } else if stack.contains(&c) {
                    while let Some(close) = stack.pop() {
                        out.push(close);
                        if close == c {
                            break;
                        }
                    }
                }
            }
            _ => out.push(c),
        }
    }
    if in_str {
        if esc {
            // Avoid escaping our synthesized closing quote when truncated mid-escape.
            out.pop();
        }
        out.push('"');
    }
    trim_trailing_comma(&mut out);
    while let Some(close) = stack.pop() {
        out.push(close);
    }
    (out, in_str)
}

fn trim_trailing_comma(out: &mut String) {
    while out.ends_with(|c: char| c.is_whitespace()) {
        out.pop();
    }
    if out.ends_with(',') {
        out.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_json_and_empty_need_no_repair() {
        assert_eq!(parse_args("").unwrap(), (json!({}), None));
        assert_eq!(parse_args("   ").unwrap(), (json!({}), None));
        assert_eq!(parse_args(r#"{"path":"a.rs"}"#).unwrap(), (json!({"path": "a.rs"}), None));
    }

    #[test]
    fn unwraps_double_encoded_json_object_strings() {
        let raw = r#""{\"path\":\"a.rs\",\"limit\":10}""#;
        assert_eq!(parse_args(raw).unwrap(), (json!({"path": "a.rs", "limit": 10}), Some(RepairKind::UnwrappedString)));
    }

    #[test]
    fn strips_closed_and_unclosed_markdown_fences() {
        let closed = "```json\n{\"path\": \"a.rs\"}\n```";
        assert_eq!(parse_args(closed).unwrap(), (json!({"path": "a.rs"}), Some(RepairKind::FenceStripped)));
        let unclosed = "```json\n{\"path\": \"a.rs\"}";
        assert_eq!(parse_args(unclosed).unwrap(), (json!({"path": "a.rs"}), Some(RepairKind::FenceStripped)));
    }

    #[test]
    fn repairs_trailing_commas_raw_newlines_stray_closers_and_truncation() {
        let raw = "{\"path\":\"a.rs\",\"content\":\"line1\nline2\",}}";
        assert_eq!(
            parse_args(raw).unwrap(),
            (json!({"path": "a.rs", "content": "line1\nline2"}), Some(RepairKind::Balanced))
        );
        // Truncated mid-escape inside a string value.
        let cut = "{\"path\":\"a.rs\",\"content\":\"hi\\";
        assert_eq!(parse_args(cut).unwrap(), (json!({"path": "a.rs", "content": "hi"}), Some(RepairKind::OpenString)));
    }

    #[test]
    fn wire_args_are_always_an_object_and_valid_ones_are_untouched() {
        let spaced = r#"{ "b": 1, "a" : "x" }"#;
        assert!(matches!(wire_args(spaced), Cow::Borrowed(s) if s == spaced));
        assert_eq!(wire_args(r#"{"path":"a.rs","content":"hal"#), r#"{"path":"a.rs","content":"hal"}"#);
        for bad in ["", "not json", "[1]", "null", "3"] {
            assert_eq!(wire_args(bad), "{}", "{bad:?}");
        }
    }

    #[test]
    fn unrecoverable_garbage_fails_closed() {
        assert!(parse_args("not json at all").is_err());
        assert!(parse_args("{broken").is_err());
    }
}
