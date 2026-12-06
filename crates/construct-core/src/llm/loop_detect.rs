//! Online cycle detection over streamed reasoning deltas (#452).
//!
//! The one design choice a reader must know: detection checks exact suffix
//! periodicity over a bounded 4 KB sliding window, requiring both a minimum
//! repeat count and minimum total bytes (scaled by period) plus at least one
//! alphanumeric character so formatting rules (`----`, `====`, indentation)
//! never false-positive, while any phase-shifted cycle is caught immediately.

use crate::text::tail;

/// Synthetic `finish_reason` set when the streaming loop detector aborts a
/// repeating reasoning cycle (#452); also used as the `Event::Nudge.why` label.
pub const THINKING_LOOP: &str = "thinking_loop";

/// Sliding buffer cap; trimmed back to `KEEP` bytes on char boundaries.
const WINDOW: usize = 4096;
/// Bytes retained after a trim: enough for 4 repetitions of `MAX_PERIOD`.
const KEEP: usize = 2048;
/// Longest repeating unit (in bytes) watched for verbatim loops.
const MAX_PERIOD: usize = 512;
/// New bytes accumulated between suffix checks, keeping overhead negligible.
const CHECK_STRIDE: usize = 32;
/// Minimum repeated span before any cycle can fire.
const MIN_TOTAL: usize = 120;

/// A detected repeating reasoning cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Match {
    pub period: usize,
    pub repeats: usize,
}

/// Streaming reasoning-loop detector owned by one SSE `Accumulator`.
#[derive(Default)]
pub(super) struct Detector {
    buf: String,
    since_check: usize,
}

impl Detector {
    /// Feed a new reasoning delta. Returns `Some(Match)` as soon as a
    /// repeating cycle crosses the threshold.
    pub(super) fn push(&mut self, delta: &str) -> Option<Match> {
        if delta.is_empty() {
            return None;
        }
        if delta.len() >= KEEP {
            self.buf.clear();
            self.buf.push_str(tail(delta, KEEP));
            self.since_check = CHECK_STRIDE;
        } else {
            self.buf.push_str(delta);
            self.since_check += delta.len();
            if self.buf.len() > WINDOW {
                self.buf = tail(&self.buf, KEEP).to_string();
            }
        }
        if self.since_check < CHECK_STRIDE {
            return None;
        }
        self.since_check = 0;
        detect(&self.buf)
    }

    /// Clear buffered reasoning when the model moves on to real content or tool calls.
    pub(super) fn reset(&mut self) {
        self.buf.clear();
        self.since_check = 0;
    }
}

/// Minimum `(consecutive_repeats, total_bytes)` for a cycle of length `period`.
fn threshold(period: usize) -> (usize, usize) {
    match period {
        1..=3 => (40, MIN_TOTAL),
        4..=24 => (12, MIN_TOTAL),
        25..=120 => (6, 180),
        _ => (4, period * 4),
    }
}

/// Check whether `s` ends in a verbatim repeating cycle that crosses `threshold`.
fn detect(s: &str) -> Option<Match> {
    let bytes = s.as_bytes();
    let n = bytes.len();
    if n < MIN_TOTAL {
        return None;
    }
    let max_p = MAX_PERIOD.min(n / 4);
    for p in 1..=max_p {
        let (min_repeats, min_total) = threshold(p);
        if n < p * min_repeats || n < min_total {
            continue;
        }
        let split = n - p;
        if !s.is_char_boundary(split) {
            continue;
        }
        // Reject ~99.9% of non-matching periods in two byte comparisons.
        if bytes[n - 1] != bytes[split - 1] || bytes[split] != bytes[split - p] {
            continue;
        }
        let unit = &bytes[split..];
        let mut repeats = 1;
        let mut pos = split;
        while pos >= p && &bytes[pos - p..pos] == unit {
            repeats += 1;
            pos -= p;
        }
        if repeats < min_repeats || repeats * p < min_total {
            continue;
        }
        let Some(unit_str) = s.get(split..) else { continue };
        if !unit_str.chars().any(char::is_alphanumeric) {
            continue;
        }
        return Some(Match { period: p, repeats });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catches_short_exact_cycles_like_the_benchmark_openat2_loops() {
        let mut d = Detector::default();
        let mut hit = None;
        for _ in 0..25 {
            if let Some(m) = d.push("Wait, no. ") {
                hit = Some(m);
                break;
            }
        }
        let m = hit.expect("should detect 10-byte cycle");
        assert_eq!(m.period, 10);
        assert!(m.repeats >= 12);
    }

    #[test]
    fn catches_phase_shifted_and_single_chunk_cycles() {
        let mut d = Detector::default();
        let chunk = format!("prefix text before loop {}let me", "let me check ".repeat(15));
        let m = d.push(&chunk).expect("should detect phase-shifted cycle in one chunk");
        assert_eq!(m.period, 13);
        assert!(m.repeats >= 12);
    }

    #[test]
    fn catches_long_paragraph_cycles_at_four_repetitions() {
        let para = "Let me carefully re-verify the openat2 syscall flags and struct layout in the sandbox helper before making any edits to the Linux policy module. ";
        assert!(para.len() > 120 && para.len() <= MAX_PERIOD);
        let mut d = Detector::default();
        for _ in 0..3 {
            assert_eq!(d.push(para), None, "3 copies should not trigger yet");
        }
        let m = d.push(para).expect("4th consecutive identical paragraph triggers");
        assert_eq!(m.period, para.len());
        assert_eq!(m.repeats, 4);
    }

    #[test]
    fn ignores_formatting_dividers_whitespace_and_normal_reasoning() {
        let mut d = Detector::default();
        assert_eq!(d.push(&"-".repeat(400)), None);
        assert_eq!(d.push(&"=".repeat(400)), None);
        assert_eq!(d.push(&" ".repeat(400)), None);
        assert_eq!(d.push(&"| --- ".repeat(60)), None);
        assert_eq!(d.push(&"\n\n".repeat(150)), None);

        let normal: String = (0..80)
            .map(|i| format!("Step {i}: inspect crates/construct-core/src/file_{i}.rs for changes.\n"))
            .collect();
        assert_eq!(d.push(&normal), None);
    }

    #[test]
    fn handles_multibyte_utf8_and_resets_when_content_arrives() {
        let mut d = Detector::default();
        let unit = "考え中… ";
        let mut hit = None;
        for _ in 0..20 {
            if let Some(m) = d.push(unit) {
                hit = Some(m);
                break;
            }
        }
        assert!(hit.is_some());
        d.reset();
        assert_eq!(d.push("考え中… "), None);
    }
}
