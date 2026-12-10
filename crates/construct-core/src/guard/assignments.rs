//! Key=value secret assignment detection and scrubbing (`SECRET=...`,
//! `DB_PASSWORD: ...`), shared by `guard::check` and `guard::Redactor` (#450).
//!
//! Tool-output scrubbing stays conservative on source code: unquoted type
//! expressions (`Option<String>`, `Self::default()`), bare type names (`String`)
//! and `SCREAMING_SNAKE_CASE` env-var-name references (`api_key_secret =
//! "OPENAI_API_KEY"`) are left untouched.

use super::patterns::placeholder;

/// Names that say the value next to them is a secret.
const SECRET_NAMES: &[&str] =
    &["password", "passwd", "secret", "token", "api_key", "apikey", "api-key", "access_key", "private_key"];

/// The secret-sounding name in `name=value` or `name: value` (for `check`).
pub(super) fn named_secret(content: &str) -> Option<String> {
    let words: Vec<&str> = content.split_whitespace().collect();
    for (i, w) in words.iter().enumerate() {
        let (name, value) = match w.split_once(['=', ':']) {
            Some((n, v)) if !v.is_empty() => (n, v.to_string()),
            Some((n, _)) => (n, words.get(i + 1).map(|v| v.to_string()).unwrap_or_default()),
            None => continue,
        };
        let name = name.trim_matches(|c: char| !c.is_alphanumeric() && c != '_' && c != '-').to_lowercase();
        if !SECRET_NAMES.iter().any(|s| name.ends_with(s)) {
            continue;
        }
        let value = value.trim_matches(|c: char| "'\"`,;.".contains(c));
        if value.len() >= 6 && !placeholder(value) && !value.chars().all(|c| c.is_ascii_lowercase()) {
            return Some(name);
        }
    }
    None
}

/// Scrub `SECRET=value` / `password: value` lines conservatively so source code
/// types and `SCREAMING_SNAKE_CASE` env var names are left untouched.
pub(super) fn redact(input: &str) -> (String, usize) {
    let mut out = String::with_capacity(input.len());
    let mut count = 0usize;
    for chunk in input.split_inclusive('\n') {
        let (line, nl) = match chunk.strip_suffix('\n') {
            Some(l) => (l, "\n"),
            None => (chunk, ""),
        };
        let (scrubbed, n) = redact_line(line);
        out.push_str(&scrubbed);
        out.push_str(nl);
        count += n;
    }
    (out, count)
}

fn redact_line(line: &str) -> (String, usize) {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut count = 0usize;
    let mut pos = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if !matches!(bytes[i], b'=' | b':') {
            i += 1;
            continue;
        }
        // Skip `::`, `==`, `=>`, `:=`, `!=`.
        let prev = i.checked_sub(1).and_then(|p| bytes.get(p).copied());
        let next = bytes.get(i + 1).copied();
        if matches!(next, Some(b'=' | b':' | b'>')) || matches!(prev, Some(b':' | b'=' | b'!')) {
            i += 1;
            continue;
        }
        let key_end = line.get(pos..i).unwrap_or("").trim_end_matches([' ', '\t', '"', '\'']).len() + pos;
        let key_start = line
            .get(pos..key_end)
            .and_then(|s| s.rfind(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-'))
            .map(|rel| pos + rel + 1)
            .unwrap_or(pos);
        let key = line.get(key_start..key_end).unwrap_or("").to_ascii_lowercase();
        if !SECRET_NAMES.iter().any(|s| key.ends_with(s)) {
            i += 1;
            continue;
        }
        let mut vstart = i + 1;
        while vstart < bytes.len() && matches!(bytes[vstart], b' ' | b'\t') {
            vstart += 1;
        }
        if vstart >= bytes.len() {
            i += 1;
            continue;
        }
        let (val_start, val_end, quoted) = extract_value_span(line, vstart);
        let val = line.get(val_start..val_end).unwrap_or("");
        if is_secret_assignment_value(val, quoted) {
            out.push_str(line.get(pos..val_start).unwrap_or(""));
            out.push_str("[REDACTED]");
            count += 1;
            pos = val_end;
            i = val_end;
        } else {
            i += 1;
        }
    }
    out.push_str(line.get(pos..).unwrap_or(""));
    (out, count)
}

fn extract_value_span(line: &str, start: usize) -> (usize, usize, bool) {
    let bytes = line.as_bytes();
    if matches!(bytes[start], b'"' | b'\'') {
        let q = bytes[start];
        let mut end = start + 1;
        while end < bytes.len() && bytes[end] != q {
            if bytes[end] == b'\\' && end + 1 < bytes.len() {
                end += 2;
            } else {
                end += 1;
            }
        }
        return (start + 1, end, true);
    }
    let mut end = start;
    while end < bytes.len() && !bytes[end].is_ascii_whitespace() && !matches!(bytes[end], b',' | b';' | b')' | b']') {
        end += 1;
    }
    (start, end, false)
}

fn is_secret_assignment_value(val: &str, quoted: bool) -> bool {
    if val.len() < 6 || placeholder(val) || val.chars().all(|c| c.is_ascii_lowercase()) {
        return false;
    }
    if !quoted && (val.contains("::") || val.contains("->") || val.contains('(') || val.contains('<')) {
        return false;
    }
    if val.bytes().all(|b| b.is_ascii_uppercase() || b == b'_') {
        return false;
    }
    let has_alpha = val.bytes().any(|b| b.is_ascii_alphabetic());
    let has_digit = val.bytes().any(|b| b.is_ascii_digit());
    let has_sym = val.bytes().any(|b| !b.is_ascii_alphanumeric() && b != b'_');
    has_alpha && (has_digit || has_sym)
}
