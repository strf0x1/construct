//! A crude word-overlap score between two texts, for the learning pass's
//! "is this the same lesson again?" checks (gate, ledger, playbook).
//!
//! The design choice a reader must know: it is lexical on purpose. It runs on
//! every candidate the learner keeps, offline and in microseconds, and only
//! has to catch near-repeats, not paraphrases. (It began as the local
//! router's fallback; the router is gone, ADR 0081.)

use std::collections::HashSet;

const STOP: &[&str] = &[
    "the", "and", "for", "with", "this", "that", "you", "your", "are", "can", "how", "what", "when", "use", "from",
    "into", "not", "all", "any", "but", "have", "has", "was", "will", "about", "then", "them", "their", "its", "our",
    "out", "get", "set", "make", "please", "want", "need", "like", "just",
];

fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 2 && !STOP.contains(w))
        .map(|w| w.trim_end_matches('s').to_string())
        .collect()
}

/// Share of `doc`'s words that appear in `text`, weighted toward rarer
/// (longer) words.
pub(crate) fn overlap(text: &str, doc: &str) -> f32 {
    let r: HashSet<String> = words(text).into_iter().collect();
    let d = words(doc);
    if d.is_empty() || r.is_empty() {
        return 0.0;
    }
    let total: f32 = d.iter().map(|w| w.len() as f32).sum();
    let hit: f32 = d.iter().filter(|w| r.contains(*w)).map(|w| w.len() as f32).sum();
    hit / total
}

#[cfg(test)]
mod tests {
    use super::overlap;

    #[test]
    fn shared_words_score_and_stop_words_do_not() {
        assert_eq!(overlap("", "anything"), 0.0);
        assert_eq!(overlap("the and for", "the and for"), 0.0);
        assert!((overlap("bisect the failing commit", "bisect commits") - 1.0).abs() < 1e-6);
        assert!(overlap("release the build", "sign the release tarball") < 0.5);
    }
}
