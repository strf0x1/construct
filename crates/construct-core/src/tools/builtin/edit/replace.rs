//! Exact-text replacement with opencode's forgiving tiers: an exact match
//! first, then one that ignores typographic quote/dash/space variants, then a
//! line-wise match that ignores trailing whitespace. CRLF files are matched in
//! their LF view and keep their endings.

use crate::tools::ToolError;

#[derive(Clone, Copy)]
struct Span {
    start: usize,
    end: usize,
}

fn normalize_char(c: char) -> char {
    match c {
        '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => '\'',
        '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' => '"',
        '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
        '\u{00A0}' | '\u{2002}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}' => ' ',
        c => c,
    }
}

/// Normalize while keeping byte offsets valid: every replacement above maps
/// to an ASCII char, so we record where each normalized byte came from.
fn normalized_with_map(s: &str) -> (String, Vec<usize>) {
    let mut out = String::with_capacity(s.len());
    let mut map = Vec::with_capacity(s.len() + 1);
    for (i, c) in s.char_indices() {
        let n = normalize_char(c);
        for _ in 0..n.len_utf8() {
            map.push(i);
        }
        out.push(n);
    }
    map.push(s.len());
    (out, map)
}

fn find_all(hay: &str, needle: &str) -> Vec<Span> {
    hay.match_indices(needle).map(|(start, m)| Span { start, end: start + m.len() }).collect()
}

fn find_lines(hay: &str, needle: &str) -> Vec<Span> {
    let trailing_nl = needle.ends_with('\n');
    let mut want: Vec<&str> = needle.split('\n').collect();
    if trailing_nl {
        want.pop();
    }
    let key = |s: &str| s.trim_end().chars().map(normalize_char).collect::<String>();
    let want: Vec<String> = want.iter().map(|l| key(l)).collect();
    // (start, end_without_newline, end_with_newline)
    let mut lines = Vec::new();
    let mut pos = 0;
    for l in hay.split_inclusive('\n') {
        let body = l.strip_suffix('\n').unwrap_or(l);
        lines.push((pos, pos + body.len(), pos + l.len(), body));
        pos += l.len();
    }
    let mut out: Vec<Span> = Vec::new();
    if want.is_empty() {
        return out;
    }
    for i in 0..lines.len() {
        if i + want.len() > lines.len() {
            break;
        }
        if (0..want.len()).all(|k| key(lines[i + k].3) == want[k]) {
            let last = lines[i + want.len() - 1];
            let end = if trailing_nl { last.2 } else { last.1 };
            let span = Span { start: lines[i].0, end };
            if !out.iter().any(|m| m.end > span.start && m.start < span.end) {
                out.push(span);
            }
        }
    }
    out
}

fn locate(view: &str, search: &str) -> Vec<Span> {
    let exact = find_all(view, search);
    if !exact.is_empty() {
        return exact;
    }
    let (nview, map) = normalized_with_map(view);
    let (nsearch, _) = normalized_with_map(search);
    let fuzzy: Vec<Span> =
        find_all(&nview, &nsearch).into_iter().map(|s| Span { start: map[s.start], end: map[s.end] }).collect();
    if !fuzzy.is_empty() {
        return fuzzy;
    }
    find_lines(view, search)
}

/// One replacement in a batch: `old` must match the original text.
pub struct EditSpec<'a> {
    pub old: &'a str,
    pub new: &'a str,
    pub all: bool,
}

/// Replace several edits in one pass over the original text. Every edit is
/// located against the original file, never against earlier edits; ranges
/// that overlap (including duplicates and nesting) are rejected before any
/// write. A failure in any edit aborts the whole batch.
pub fn replace_batch(text: &str, edits: &[EditSpec]) -> Result<String, ToolError> {
    if edits.is_empty() {
        return Err(ToolError::new("no_change", "no edits given"));
    }
    // A leading BOM is excluded from matching and reattached byte-for-byte
    // after the write; files without one never gain one.
    let bom = text.strip_prefix('\u{feff}').is_some();
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    let crlf = body.contains("\r\n");
    let view = if crlf { body.replace("\r\n", "\n") } else { body.to_string() };
    let mut located: Vec<(usize, Vec<Span>, &str)> = Vec::new();
    for (i, e) in edits.iter().enumerate() {
        if e.old.is_empty() {
            return Err(ToolError::new(
                "no_change",
                format!("edit {}: old_text is empty; use write to create or overwrite a file", i + 1),
            ));
        }
        if e.old == e.new {
            return Err(ToolError::new(
                "no_change",
                format!("edit {}: old_text and new_text are identical; nothing to change", i + 1),
            ));
        }
        let search = e.old.replace("\r\n", "\n");
        let spans = locate(&view, &search);
        match spans.len() {
            0 => {
                let hint = closest_snippet(&view, &search);
                let msg = match hint {
                    Some(snip) => format!(
                        "edit {}: old_text not found. It must match the file exactly, including indentation; copy from the snippet below or re-read the file.\n{snip}",
                        i + 1
                    ),
                    None => format!(
                        "edit {}: old_text not found. It must match the file exactly, including indentation; re-read the file and copy the text",
                        i + 1
                    ),
                };
                return Err(ToolError::new("not_found", msg));
            }
            1 => {}
            n if !e.all => {
                return Err(ToolError::new(
                    "ambiguous",
                    format!(
                        "edit {}: old_text matches {n} places ({}); add surrounding lines to make it unique, or set replace_all",
                        i + 1,
                        ambiguous_lines(&view, &spans),
                    ),
                ));
            }
            _ => {}
        }
        located.push((i, spans, e.new));
    }
    // Overlap check across all edits' spans.
    let mut all_spans: Vec<(usize, usize, usize)> = Vec::new();
    for (i, spans, _) in &located {
        for s in spans {
            all_spans.push((s.start, s.end, *i));
        }
    }
    all_spans.sort_by_key(|(st, _, _)| *st);
    for w in all_spans.windows(2) {
        if w[1].0 < w[0].1 {
            return Err(ToolError::new(
                "overlap",
                format!("edits {} and {} overlap or nest; make them disjoint", w[0].2 + 1, w[1].2 + 1),
            ));
        }
    }
    let mut out = view.clone();
    let mut order: Vec<usize> = (0..located.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(located[i].1.iter().map(|s| s.start).max().unwrap_or(0)));
    for i in order {
        let (_, spans, new) = &located[i];
        let replacement = new.replace("\r\n", "\n");
        for s in spans.iter().rev() {
            out.replace_range(s.start..s.end, &replacement);
        }
    }
    let out = if crlf { out.replace('\n', "\r\n") } else { out };
    Ok(if bom { format!("\u{feff}{out}") } else { out })
}

/// Replace `old` with `new` in `text`. Unless `all`, `old` must match exactly
/// once. Error messages are written for the model to act on; codes are
/// `no_change`, `not_found` and `ambiguous`.
pub fn replace_once(text: &str, old: &str, new: &str, all: bool) -> Result<String, ToolError> {
    replace_batch(text, &[EditSpec { old, new, all }])
}

fn ambiguous_lines(view: &str, spans: &[Span]) -> String {
    let shown: Vec<String> = spans
        .iter()
        .take(8)
        .map(|s| {
            let line = view.get(..s.start).map_or(1, |p| p.bytes().filter(|&b| b == b'\n').count() + 1);
            line.to_string()
        })
        .collect();
    if spans.len() > 8 {
        format!("lines {}, … +{} more", shown.join(", "), spans.len() - 8)
    } else {
        format!("lines {}", shown.join(", "))
    }
}

/// Find the closest approximate region in `view` for a failed `old_text`
/// search and return a numbered snippet so the model can fix the edit in one step (#452).
fn closest_snippet(view: &str, search: &str) -> Option<String> {
    let norm = |s: &str| s.trim().chars().map(normalize_char).collect::<String>();
    let want: Vec<String> = search.lines().map(norm).filter(|l| !l.is_empty()).collect();
    if want.is_empty() {
        return None;
    }
    let file_lines: Vec<&str> = view.lines().collect();
    if file_lines.is_empty() {
        return None;
    }
    let file_norm: Vec<String> = file_lines.iter().map(|l| norm(l)).collect();
    let want_tokens: Vec<&str> = want
        .iter()
        .flat_map(|l| l.split(|c: char| !c.is_alphanumeric() && c != '_'))
        .filter(|t| t.len() >= 3)
        .collect();

    let window = want.len().min(file_lines.len());
    let mut best: Option<(usize, usize)> = None;
    for start in 0..=file_lines.len().saturating_sub(window) {
        let mut exact = 0usize;
        let mut score = 0usize;
        for (k, w) in want.iter().enumerate().take(window) {
            let f = &file_norm[start + k];
            if f == w {
                exact += 1;
                score += 4;
            } else if w.len() >= 6 && f.len() >= 6 && (f.contains(w.as_str()) || w.contains(f.as_str())) {
                score += 2;
            }
        }
        if score == 0 && !want_tokens.is_empty() {
            let slice = &file_norm[start..start + window];
            let hits = want_tokens.iter().filter(|&&t| slice.iter().any(|f| f.contains(t))).count();
            if hits > 0 && hits * 2 >= want_tokens.len() {
                score = hits;
            }
        }
        if (exact > 0 || score >= 2) && best.is_none_or(|(_, s)| score > s) {
            best = Some((start, score));
        }
    }
    let (start, _) = best?;
    let from = start.saturating_sub(2);
    let to = (start + window + 2).min(file_lines.len()).min(from + 12);
    let mut out = format!("Closest match around line {}:", start + 1);
    for (i, line) in file_lines.iter().enumerate().take(to).skip(from) {
        out.push_str(&format!("\n{:>5}\t{}", i + 1, crate::text::truncate(line, 200)));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::prop;
    use proptest::prelude::*;

    const CODE: &[&str] =
        &["\n", "\r\n", "    ", "{", "}", "\u{2019}", "\u{201c}", "\u{2014}", "\u{a0}", "fn ", "x", " \n"];

    proptest! {
        #![proptest_config(prop::config())]

        #[test]
        fn replace_never_panics(
            text in prop::text_with(CODE),
            old in prop::text_with(CODE),
            new in prop::text_with(CODE),
            all in any::<bool>(),
        ) {
            let _ = replace_once(&text, &old, &new, all);
        }

        /// The tool's promise: an `old` found once is swapped for `new`,
        /// and the rest of the file is left byte for byte.
        #[test]
        fn a_unique_match_is_replaced_and_nothing_else_moves(
            before in prop::text_with(CODE),
            old in prop::text_with(CODE),
            after in prop::text_with(CODE),
            new in prop::text_with(CODE),
        ) {
            // CRLF files are rewritten in full; their promise is the e2e tests'.
            let [before, old, after, new] = [before, old, after, new].map(|s| s.replace('\r', ""));
            let text = format!("{before}{old}{after}");
            prop_assume!(!old.is_empty() && old != new && text.matches(old.as_str()).count() == 1);
            let out = replace_once(&text, &old, &new, false).unwrap();
            prop_assert_eq!(out, format!("{before}{new}{after}"));
        }
    }
}
