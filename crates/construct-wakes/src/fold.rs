//! Folding a burst into one wake event: the files a `file` trigger saw
//! change, and the lines a `log` trigger saw match.
//!
//! The design choice: both are pure and bounded. However many changes or
//! lines a burst holds, the event carries counts and at most a fixed number
//! of names or lines, each cut to `LINE_MAX` characters, so a flood can
//! never make a wake message large.

use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};

/// Lines kept from the start and from the end of a burst of log matches.
pub(crate) const HEAD: usize = 5;
pub(crate) const TAIL: usize = 5;
/// Characters kept of one line.
pub(crate) const LINE_MAX: usize = 400;
/// Paths listed per kind of change.
pub(crate) const PATHS_MAX: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    Created,
    Modified,
    Removed,
}

/// The net change to each path over a burst.
#[derive(Debug, Default)]
pub(crate) struct Changes(BTreeMap<PathBuf, Change>);

impl Changes {
    /// The difference between two scans.
    pub(crate) fn between<T: PartialEq>(before: &BTreeMap<PathBuf, T>, after: &BTreeMap<PathBuf, T>) -> Self {
        let mut c = Self::default();
        for (p, s) in after {
            match before.get(p) {
                None => c.add(p, Change::Created),
                Some(old) if old != s => c.add(p, Change::Modified),
                Some(_) => {}
            }
        }
        for p in before.keys().filter(|p| !after.contains_key(*p)) {
            c.add(p, Change::Removed);
        }
        c
    }

    /// Fold one more change to `p` in: a file made and changed is made, one
    /// made and removed never happened, one removed and made again changed.
    pub(crate) fn add(&mut self, p: &Path, now: Change) {
        use Change::{Created, Modified, Removed};
        let next = match (self.0.get(p).copied(), now) {
            (None, c) => Some(c),
            (Some(Created), Modified) => Some(Created),
            (Some(Created), Removed) => None,
            (Some(Removed), Created) => Some(Modified),
            (Some(_), c) => Some(c),
        };
        match next {
            Some(c) => self.0.insert(p.to_path_buf(), c),
            None => self.0.remove(p),
        };
    }

    pub(crate) fn merge(&mut self, other: Changes) {
        for (p, c) in other.0 {
            self.add(&p, c);
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The event's summary and data, naming paths with `show`, and empty again.
    pub(crate) fn take(&mut self, show: &dyn Fn(&Path) -> String) -> (String, Value) {
        let all = std::mem::take(&mut self.0);
        let list = |want: Change| -> Vec<String> {
            all.iter().filter(|(_, c)| **c == want).map(|(p, _)| cut(&show(p))).collect()
        };
        let (made, changed, gone) = (list(Change::Created), list(Change::Modified), list(Change::Removed));
        let mut words = Vec::new();
        for (verb, l) in [("created", &made), ("modified", &changed), ("removed", &gone)] {
            if !l.is_empty() {
                let shown: Vec<&str> = l.iter().take(3).map(String::as_str).collect();
                let more = if l.len() > 3 { format!(" and {} more", l.len() - 3) } else { String::new() };
                words.push(format!("{verb} {}{more}", shown.join(", ")));
            }
        }
        let summary = format!("{} file(s) changed: {}", all.len(), words.join("; "));
        let capped = |l: Vec<String>| -> Value {
            let more = l.len().saturating_sub(PATHS_MAX);
            let shown: Vec<String> = l.into_iter().take(PATHS_MAX).collect();
            if more > 0 { json!({ "paths": shown, "more": more }) } else { json!(shown) }
        };
        (summary, json!({ "created": capped(made), "modified": capped(changed), "removed": capped(gone) }))
    }
}

/// The lines of a burst of log matches: how many, and the first and last few.
#[derive(Debug, Default)]
pub(crate) struct Lines {
    count: u64,
    head: Vec<String>,
    tail: VecDeque<String>,
}

impl Lines {
    pub(crate) fn push(&mut self, line: &str) {
        self.count += 1;
        let line = cut(line);
        if self.head.len() < HEAD {
            self.head.push(line);
            return;
        }
        if self.tail.len() == TAIL {
            self.tail.pop_front();
        }
        self.tail.push_back(line);
    }

    pub(crate) fn count(&self) -> u64 {
        self.count
    }

    /// The burst as event data, and empty again.
    pub(crate) fn take(&mut self) -> Value {
        let l = std::mem::take(self);
        let omitted = l.count.saturating_sub((l.head.len() + l.tail.len()) as u64);
        json!({ "count": l.count, "first": l.head, "last": l.tail, "omitted": omitted })
    }
}

/// `s` cut to `LINE_MAX` characters, marked when it was.
fn cut(s: &str) -> String {
    match s.char_indices().nth(LINE_MAX) {
        Some((at, _)) => format!("{}…", s.get(..at).unwrap_or(s)),
        None => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn an_editor_save_burst_nets_to_one_change_per_path() {
        let mut c = Changes::default();
        // temp file written, renamed over the original, temp gone.
        c.add(&p("a.txt.swp"), Change::Created);
        c.add(&p("a.txt"), Change::Removed);
        c.add(&p("a.txt"), Change::Created);
        c.add(&p("a.txt.swp"), Change::Removed);
        c.add(&p("new.txt"), Change::Created);
        c.add(&p("new.txt"), Change::Modified);
        let (summary, data) = c.take(&|p| p.display().to_string());
        assert_eq!(summary, "2 file(s) changed: created new.txt; modified a.txt");
        assert_eq!(data, json!({ "created": ["new.txt"], "modified": ["a.txt"], "removed": [] }));
        assert!(c.is_empty());
    }

    #[test]
    fn scans_differ_by_created_modified_and_removed() {
        let before = BTreeMap::from([(p("a"), 1), (p("b"), 1)]);
        let after = BTreeMap::from([(p("b"), 2), (p("c"), 1)]);
        let (summary, _) = Changes::between(&before, &after).take(&|p| p.display().to_string());
        assert_eq!(summary, "3 file(s) changed: created c; modified b; removed a");
    }

    #[test]
    fn a_flood_of_lines_keeps_a_count_and_a_bounded_head_and_tail() {
        let mut l = Lines::default();
        for i in 0..200 {
            l.push(&format!("line {i} {}", "x".repeat(if i == 0 { 1000 } else { 0 })));
        }
        let d = l.take();
        assert_eq!((d["count"].as_u64(), d["omitted"].as_u64()), (Some(200), Some(190)));
        assert_eq!(d["first"].as_array().unwrap().len(), HEAD);
        assert_eq!(d["last"][TAIL - 1], "line 199 ");
        assert_eq!(d["first"][0].as_str().unwrap().chars().count(), LINE_MAX + 1, "cut and marked");
        let mut few = Lines::default();
        few.push("one");
        assert_eq!(few.take(), json!({ "count": 1, "first": ["one"], "last": [], "omitted": 0 }));
    }
}
