//! Pattern-based credential detection and redaction shared by `guard::check`
//! (memory/skill/playbook admission) and `guard::Redactor` (tool output
//! scrubbing, #450).
//!
//! The design choice: detectors stay conservative on source-code constructs
//! (Rust types like `String`, `Option<T>`, or `SCREAMING_SNAKE_CASE` env var
//! names) so redacting `read`/`grep`/`cargo test` output keeps false positives
//! near zero while catching real keys, JWTs, PEM blocks, URL passwords and
//! assigned secrets.

use super::assignments;

/// Prefixes of real credentials, with the shortest real length.
const KEY_PREFIXES: &[(&str, usize)] = &[
    ("sk-", 20),
    ("sk_live_", 20),
    ("rk_live_", 20),
    ("ghp_", 20),
    ("gho_", 20),
    ("ghs_", 20),
    ("ghu_", 20),
    ("ghr_", 20),
    ("github_pat_", 20),
    ("glpat-", 20),
    ("xoxb-", 20),
    ("xoxp-", 20),
    ("xoxa-", 20),
    ("xoxr-", 20),
    ("AIza", 35),
    ("npm_", 20),
    ("hf_", 25),
    ("SG.", 30),
];

const SEPARATORS: &str = "=:'\"`,;()[]{}<>";

/// `<token>`, `{key}`, `$API_KEY`, `${X}`, `***`, `...`, `[REDACTED...]`:
/// saying where a secret comes from, not the secret.
pub(super) fn placeholder(v: &str) -> bool {
    v.starts_with('<')
        || v.starts_with('{')
        || v.starts_with('$')
        || v.starts_with("[REDACTED")
        || v.chars().all(|c| c == '*' || c == '.' || c == 'x')
}

pub(super) fn key_like(w: &str) -> Option<&'static str> {
    if KEY_PREFIXES.iter().any(|(p, min)| w.starts_with(p) && w.len() >= *min) {
        return Some("an API key or token");
    }
    if is_aws_access_key(w) {
        return Some("an AWS access key");
    }
    if is_jwt(w) {
        return Some("a JWT");
    }
    None
}

fn key_tag(w: &str) -> Option<&'static str> {
    if KEY_PREFIXES.iter().any(|(p, min)| w.starts_with(p) && w.len() >= *min) {
        return Some("[REDACTED:API_KEY]");
    }
    if is_aws_access_key(w) {
        return Some("[REDACTED:AWS_ACCESS_KEY]");
    }
    if is_jwt(w) {
        return Some("[REDACTED:JWT]");
    }
    None
}

fn is_aws_access_key(w: &str) -> bool {
    w.len() == 20
        && (w.strip_prefix("AKIA").or_else(|| w.strip_prefix("ASIA")))
            .is_some_and(|r| r.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
}

fn is_jwt(w: &str) -> bool {
    if !w.starts_with("eyJ") || w.len() <= 30 {
        return false;
    }
    let mut parts = w.split('.');
    let (Some(a), Some(b), Some(c), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let ok = |s: &str| !s.is_empty() && s.bytes().all(|x| x.is_ascii_alphanumeric() || x == b'-' || x == b'_');
    ok(a) && ok(b) && ok(c)
}

/// `scheme://user:password@host`, with a real password rather than a placeholder.
pub(super) fn url_with_password(w: &str) -> bool {
    url_password_span(w).is_some()
}

/// Byte span of the password inside `scheme://user:password@host`.
fn url_password_span(w: &str) -> Option<(usize, usize)> {
    let scheme_end = w.find("://")?;
    let auth_start = scheme_end + 3;
    let rest = w.get(auth_start..)?;
    let auth_len = rest.find('/').unwrap_or(rest.len());
    let auth = rest.get(..auth_len)?;
    let at = auth.rfind('@')?;
    let userinfo = auth.get(..at)?;
    let colon = userinfo.find(':')?;
    let pw = userinfo.get(colon + 1..)?;
    if pw.is_empty() || placeholder(pw) {
        return None;
    }
    Some((auth_start + colon + 1, auth_start + at))
}

/// Check `content` for credential patterns (used by `guard::check`).
pub(super) fn find_credential(content: &str, lower: &str) -> Option<String> {
    if let Some(what) = by_form(content, lower) {
        return Some(what.into());
    }
    assignments::named_secret(content).map(|name| format!("a value for {name:?}"))
}

/// A credential recognised by its own form, with no name beside it.
pub(super) fn by_form(content: &str, lower: &str) -> Option<&'static str> {
    if lower.contains("private key-----") || lower.contains("begin private key") {
        return Some("a private key");
    }
    for word in content.split(|c: char| c.is_whitespace() || SEPARATORS.contains(c)) {
        if let Some(what) = key_like(word) {
            return Some(what);
        }
    }
    if content.split_whitespace().any(url_with_password) {
        return Some("a URL with a password");
    }
    None
}

/// Scrub pattern-matched secrets from tool output, returning `(text, count)`.
pub(super) fn redact(input: &str) -> (String, usize) {
    let mut total = 0usize;
    let (s, n) = redact_pem_blocks(input);
    total += n;
    let (s, n) = redact_tokens_and_urls(&s);
    total += n;
    let (s, n) = assignments::redact(&s);
    total += n;
    (s, total)
}

/// Replace `-----BEGIN ... PRIVATE KEY-----` blocks through their matching END
/// marker (or end of text if truncated).
fn redact_pem_blocks(input: &str) -> (String, usize) {
    let lower = input.to_ascii_lowercase();
    if !lower.contains("private key-----") && !lower.contains("begin private key") {
        return (input.to_string(), 0);
    }
    let mut out = String::with_capacity(input.len());
    let mut count = 0usize;
    let mut pos = 0usize;
    while let Some(rel) = input.get(pos..).and_then(|s| s.find("-----BEGIN ")) {
        let start = pos + rel;
        let Some(hdr_end_rel) = input.get(start..).and_then(|s| s.find("-----")) else { break };
        let after_begin = start + hdr_end_rel + 5;
        let Some(hdr_close_rel) = input.get(after_begin..).and_then(|s| s.find("-----")) else { break };
        let header_end = after_begin + hdr_close_rel + 5;
        let header = input.get(start..header_end).unwrap_or("");
        if !header.to_ascii_lowercase().contains("private key") {
            out.push_str(input.get(pos..header_end).unwrap_or(""));
            pos = header_end;
            continue;
        }
        out.push_str(input.get(pos..start).unwrap_or(""));
        out.push_str("[REDACTED:PRIVATE_KEY]");
        count += 1;
        // Advance past matching `-----END ... PRIVATE KEY-----` if present.
        let end_pos = input
            .get(header_end..)
            .and_then(|rest| {
                let end_start = rest.find("-----END ")?;
                let after = end_start + 9;
                let close = rest.get(after..)?.find("-----")?;
                Some(header_end + after + close + 5)
            })
            .unwrap_or(input.len());
        pos = end_pos;
    }
    out.push_str(input.get(pos..).unwrap_or(""));
    (out, count)
}

/// Replace URL passwords, API keys, AWS access keys and JWTs while preserving
/// surrounding whitespace and punctuation.
fn redact_tokens_and_urls(input: &str) -> (String, usize) {
    let mut out = String::with_capacity(input.len());
    let mut count = 0usize;
    let mut pos = 0usize;
    for (idx, ch) in input.char_indices() {
        if ch.is_whitespace() {
            if pos < idx {
                let (rep, n) = scrub_ws_token(input.get(pos..idx).unwrap_or(""));
                out.push_str(&rep);
                count += n;
            }
            out.push(ch);
            pos = idx + ch.len_utf8();
        }
    }
    if pos < input.len() {
        let (rep, n) = scrub_ws_token(input.get(pos..).unwrap_or(""));
        out.push_str(&rep);
        count += n;
    }
    (out, count)
}

fn scrub_ws_token(tok: &str) -> (String, usize) {
    // First check URL with embedded password (`scheme://user:pass@host`).
    let mut current = tok.to_string();
    let mut count = 0usize;
    if let Some((a, b)) = url_password_span(&current) {
        let mut next = String::with_capacity(current.len());
        next.push_str(current.get(..a).unwrap_or(""));
        next.push_str("[REDACTED]");
        next.push_str(current.get(b..).unwrap_or(""));
        current = next;
        count += 1;
    }
    // Scan separator-delimited sub-tokens for API keys / AWS keys / JWTs.
    let mut out = String::with_capacity(current.len());
    let mut seg = 0usize;
    for (idx, ch) in current.char_indices() {
        if SEPARATORS.contains(ch) {
            if seg < idx {
                let word = current.get(seg..idx).unwrap_or("");
                if let Some(tag) = key_tag(word) {
                    out.push_str(tag);
                    count += 1;
                } else {
                    out.push_str(word);
                }
            }
            out.push(ch);
            seg = idx + ch.len_utf8();
        }
    }
    if seg < current.len() {
        let word = current.get(seg..).unwrap_or("");
        if let Some(tag) = key_tag(word) {
            out.push_str(tag);
            count += 1;
        } else {
            out.push_str(word);
        }
    }
    (out, count)
}
