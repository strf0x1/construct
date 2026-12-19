//! Suppression and cooldown selection for learned script proposals (#186):
//! sequence-family coverage and remembered rejected/empty proposals.

use super::detect::Sequence;
use crate::tools::{LearnedDecision, LearnedTool};

/// A rejected/empty proposal's family is skipped until either three new
/// sessions or four more occurrences appear.
const COOLDOWN_SESSIONS: usize = 3;
const COOLDOWN_OCCURRENCES: usize = 4;

/// Tool-name family: consecutive identical tools collapsed, argument shape
/// dropped (`bash(command) -> bash(command) -> read(path)` is `bash -> read`).
fn family(signature: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for token in signature.split(" -> ") {
        let name = token.split('(').next().unwrap_or(token);
        if out.last().map(String::as_str) != Some(name) {
            out.push(name.to_string());
        }
    }
    out
}

pub(super) fn family_key(signature: &str) -> String {
    family(signature).join(" -> ")
}

fn contiguous(short: &[String], long: &[String]) -> bool {
    !short.is_empty() && short.len() <= long.len() && long.windows(short.len()).any(|w| w == short)
}

/// A signature covers another when they share the collapsed tool-name
/// family or one family is a contiguous sub-sequence of the other.
fn related(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (fa, fb) = (family(a), family(b));
    fa == fb || contiguous(&fa, &fb) || contiguous(&fb, &fa)
}

/// Whether a healthy active learned tool already covers this sequence.
pub(super) fn covered(sequence: &Sequence, existing: &[LearnedTool]) -> bool {
    existing.iter().filter(|t| !t.retired).any(|t| t.signatures.iter().any(|s| related(&sequence.signature, s)))
}

pub(super) fn covered_by_any(signature: &str, covers: &[String]) -> bool {
    covers.iter().any(|s| related(signature, s))
}

/// A remembered rejection suppresses the family while recurrence is still
/// inside its cooldown window.
pub(super) fn rejected_recent(sequence: &Sequence, decision: &LearnedDecision) -> bool {
    sequence.sessions < decision.sessions.saturating_add(COOLDOWN_SESSIONS)
        && sequence.occurrences < decision.occurrences.saturating_add(COOLDOWN_OCCURRENCES)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seq(signature: &str, occurrences: usize, sessions: usize) -> Sequence {
        Sequence { signature: signature.into(), occurrences, sessions, examples: vec![] }
    }

    fn tool(signatures: Vec<String>, retired: bool) -> LearnedTool {
        LearnedTool {
            name: "lookup".into(),
            signatures,
            version: 1,
            calls: 1,
            successes: 1,
            failures: 0,
            retired,
            last_error: None,
            source: String::new(),
        }
    }

    #[test]
    fn a_healthy_learned_tool_covers_sequence_variants_but_a_retired_one_does_not() {
        let s = seq("read(path) -> grep(path,pattern)", 3, 3);
        let t = tool(vec!["read(path) -> read(path) -> grep(path,pattern)".into()], false);
        assert!(covered(&s, std::slice::from_ref(&t)), "repeated tools collapse to one family");
        let mut retired = t;
        retired.retired = true;
        assert!(!covered(&s, &[retired]));
    }

    #[test]
    fn a_recent_rejection_cools_down_until_recurrence_grows() {
        let s = seq("bash(command) -> bash(command)", 3, 3);
        let decision = LearnedDecision { occurrences: 3, sessions: 3 };
        assert!(rejected_recent(&s, &decision));
        assert!(!rejected_recent(&seq("bash(command) -> bash(command)", 7, 6), &decision));
    }
}
