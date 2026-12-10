//! `.env` parser shared by the sandbox's keys-only `read` view and the
//! exact-value secret redaction vault (#450).
//!
//! One parser for both roles guarantees that multiline values, quotes and
//! comments are handled identically: a line inside a multiline value is never
//! mistaken for a new key, and comments (which often hold old credentials) are
//! never emitted.

/// One `KEY=value` assignment parsed from a `.env` file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub value: String,
}

/// Parse `KEY=value` entries from `.env` text, stripping comments and handling
/// single-quoted, double-quoted, backtick-quoted, and backslash-continued
/// multiline values.
pub fn parse(content: &str) -> Vec<Entry> {
    let text = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut entries = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        // Skip horizontal whitespace and blank lines.
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        // Comment line: skip to end of line.
        if bytes[i] == b'#' {
            i = skip_to_eol(bytes, i);
            continue;
        }
        // Optional `export ` prefix.
        let line_start = i;
        if let Some(rest) = text.get(i..).and_then(|s| s.strip_prefix("export"))
            && rest.starts_with([' ', '\t'])
        {
            i += "export".len();
            while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
                i += 1;
            }
        }
        // Read key up to `=` or end of line.
        let key_start = i;
        while i < bytes.len() && !matches!(bytes[i], b'=' | b'\r' | b'\n') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            i = skip_to_eol(bytes, line_start);
            continue;
        }
        let raw_key = text.get(key_start..i).unwrap_or("").trim();
        i += 1; // consume '='
        // Skip horizontal whitespace between `=` and value.
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
            i += 1;
        }
        let (value, next) = parse_value(text, i);
        i = next;
        if is_valid_key(raw_key) {
            entries.push(Entry { key: raw_key.to_string(), value });
        }
    }
    entries
}

/// Only the variable names defined in `.env` text, in declaration order.
pub fn parse_keys(content: &str) -> Vec<String> {
    parse(content).into_iter().map(|e| e.key).collect()
}

fn is_valid_key(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else { return false };
    (first.is_ascii_alphabetic() || first == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn skip_to_eol(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
    }
    if i < bytes.len() { i + 1 } else { i }
}

fn parse_value(text: &str, start: usize) -> (String, usize) {
    let bytes = text.as_bytes();
    if start >= bytes.len() || matches!(bytes[start], b'\r' | b'\n') {
        return (String::new(), skip_to_eol(bytes, start));
    }
    // Triple-quoted multiline value (`"""..."""` or `'''...'''`).
    for delim in ["\"\"\"", "'''"] {
        if text.get(start..).is_some_and(|s| s.starts_with(delim)) {
            let body_start = start + 3;
            return match text.get(body_start..).and_then(|s| s.find(delim)) {
                Some(end) => {
                    let val = text.get(body_start..body_start + end).unwrap_or("").to_string();
                    (val, skip_to_eol(bytes, body_start + end + 3))
                }
                None => (text.get(body_start..).unwrap_or("").to_string(), bytes.len()),
            };
        }
    }
    match bytes[start] {
        b'"' => parse_double_quoted(text, start + 1),
        b'\'' => parse_literal_quoted(text, start + 1, b'\''),
        b'`' => parse_literal_quoted(text, start + 1, b'`'),
        _ => parse_unquoted(text, start),
    }
}

fn parse_double_quoted(text: &str, start: usize) -> (String, usize) {
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut i = start;
    let mut seg = start;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                out.push_str(text.get(seg..i).unwrap_or(""));
                return (out, skip_to_eol(bytes, i + 1));
            }
            b'\\' if i + 1 < bytes.len() => {
                out.push_str(text.get(seg..i).unwrap_or(""));
                let esc = bytes[i + 1];
                match esc {
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    _ => {
                        out.push('\\');
                        if let Some(ch) = text.get(i + 1..).and_then(|s| s.chars().next()) {
                            out.push(ch);
                            i += 1 + ch.len_utf8();
                            seg = i;
                            continue;
                        }
                    }
                }
                i += 2;
                seg = i;
            }
            _ => i += 1,
        }
    }
    out.push_str(text.get(seg..bytes.len()).unwrap_or(""));
    (out, bytes.len())
}

fn parse_literal_quoted(text: &str, start: usize, quote: u8) -> (String, usize) {
    let bytes = text.as_bytes();
    let mut i = start;
    while i < bytes.len() && bytes[i] != quote {
        i += 1;
    }
    let val = text.get(start..i).unwrap_or("").to_string();
    let next = if i < bytes.len() { skip_to_eol(bytes, i + 1) } else { bytes.len() };
    (val, next)
}

fn parse_unquoted(text: &str, start: usize) -> (String, usize) {
    let bytes = text.as_bytes();
    let mut out = String::new();
    let mut i = start;
    loop {
        let line_start = i;
        while i < bytes.len() && bytes[i] != b'\n' {
            i += 1;
        }
        let line = text.get(line_start..i).unwrap_or("").trim_end_matches('\r');
        // Handle trailing `\` line continuation.
        if let Some(continued) = line.strip_suffix('\\') {
            out.push_str(continued);
            if i < bytes.len() {
                i += 1; // skip '\n'
                continue;
            }
            break;
        }
        // Strip inline `#` comment preceded by whitespace.
        let clean = strip_inline_comment(line).trim_end();
        out.push_str(clean);
        if i < bytes.len() {
            i += 1;
        }
        break;
    }
    (out, i)
}

fn strip_inline_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'#' && idx > 0 && matches!(bytes[idx - 1], b' ' | b'\t') {
            return line.get(..idx).unwrap_or(line);
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_keys_and_values_and_strips_comments_and_multiline_interiors() {
        let src = "\u{feff}\
# OLD_SECRET=should-not-appear
  # indented comment
API_KEY=sk-live-secret-123456 # inline comment
export DB_PASS='super#secret!value'
PRIVATE_KEY=\"-----BEGIN PRIVATE KEY-----
FAKE_INNER=not_a_key
-----END PRIVATE KEY-----\"
BACKTICK=`line1
ALSO_FAKE=nope
line2`
CONT=part1\\
part2
EMPTY=
";
        let entries = parse(src);
        let keys: Vec<&str> = entries.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(keys, ["API_KEY", "DB_PASS", "PRIVATE_KEY", "BACKTICK", "CONT", "EMPTY"]);
        assert_eq!(entries[0].value, "sk-live-secret-123456");
        assert_eq!(entries[1].value, "super#secret!value");
        assert!(entries[2].value.contains("FAKE_INNER=not_a_key"));
        assert_eq!(entries[4].value, "part1part2");
        assert_eq!(entries[5].value, "");
    }
}
