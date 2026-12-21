//! How a changed setting reads to a person: one short value for the TUI's
//! notice, and the unit before and after as a TOML diff for the question and
//! the journal.
//!
//! The design choice: both sides are what the model saw and wrote, never the
//! file on disk, so a value hidden from the model stays hidden here too.

/// Prefix for a panel line drawn red: a loosening's effect (#581).
pub const DANGER_PREFIX: &str = "✗ ";

/// A value in one short line: tables as `{…}`, long values cut.
pub fn short(v: Option<&toml::Value>) -> String {
    match v {
        None => "removed".into(),
        Some(toml::Value::Table(_)) => "{…}".into(),
        Some(v) => crate::text::truncate(&v.to_string(), 60),
    }
}

/// The unit at `path` before (`seen`) and after (`shown`) as TOML, diffed:
/// `- ` and `+ ` lines, the rest indented. Both sides are what the model
/// saw and wrote, so a hidden value stays hidden here too.
pub fn fragment_diff(path: &[String], seen: &toml::Table, shown: &toml::Table) -> String {
    let fragment = |t: &toml::Table| {
        let Some(v) = super::view::lookup_keys(t, path) else { return String::new() };
        let nested = path.iter().rev().fold(v.clone(), |inner, k| {
            let mut t = toml::Table::new();
            t.insert(k.clone(), inner);
            toml::Value::Table(t)
        });
        toml::to_string(&nested).unwrap_or_default()
    };
    let (old, new) = (fragment(seen), fragment(shown));
    let diff = similar::TextDiff::from_lines(&old, &new);
    let lines: Vec<String> = diff
        .iter_all_changes()
        .map(|c| {
            let sign = match c.tag() {
                similar::ChangeTag::Delete => "- ",
                similar::ChangeTag::Insert => "+ ",
                similar::ChangeTag::Equal => "  ",
            };
            format!("{sign}{}", c.value().trim_end_matches('\n'))
        })
        .collect();
    crate::text::truncate(&lines.join("\n"), 4000)
}
