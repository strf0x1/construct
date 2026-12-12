//! Argument parsing for one drive-script line: quoted text, then a timeout or
//! the rest of the line.

pub(super) fn unquote(s: &str) -> String {
    let s = s.trim();
    match s.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        Some(inner) => inner.replace("\\\"", "\""),
        None => s.to_string(),
    }
}

/// Split `"text with spaces" 3000` into (text, Some(3000)).
pub(super) fn text_and_timeout(rest: &str) -> (String, Option<u64>) {
    let rest = rest.trim();
    if let Some(body) = rest.strip_prefix('"')
        && let Some((text, after)) = body.split_once('"')
    {
        return (text.to_string(), after.trim().parse().ok());
    }
    match rest.rsplit_once(' ') {
        Some((a, b)) if b.parse::<u64>().is_ok() => (unquote(a), b.parse().ok()),
        _ => (unquote(rest), None),
    }
}

/// Split `"two words" fg=#fff bold` (or `word fg=#fff bold`) into the
/// quoted or first word and the rest.
pub(super) fn text_and_rest(rest: &str) -> (String, String) {
    let rest = rest.trim();
    if let Some(body) = rest.strip_prefix('"')
        && let Some((text, after)) = body.split_once('"')
    {
        return (text.to_string(), after.trim().to_string());
    }
    let (a, b) = rest.split_once(' ').unwrap_or((rest, ""));
    (a.to_string(), b.trim().to_string())
}
