//! Streaming `<think>` / `</think>` tag splitter for OpenAI-compatible servers
//! that emit raw thinking tags in `delta.content` instead of a structured
//! `reasoning_content` field.
//!
//! The one design choice a reader must know: splitting is strictly opt-out once
//! structured reasoning arrives (`MarkerMode::Protocol`), and reasoning split
//! from raw tags leaves `Message::reasoning_field` as `None` so it is displayed
//! and journaled without inventing a wire field the server never sent (ADR 0044).

use super::Delta;
use tokio::sync::mpsc;

const THINK_OPEN: &str = "<think>";
const THINK_CLOSE: &str = "</think>";
const RESPONSE_OPEN: &str = "<response>";
const RESPONSE_CLOSE: &str = "</response>";
const MARKERS: [&str; 4] = [THINK_OPEN, THINK_CLOSE, RESPONSE_OPEN, RESPONSE_CLOSE];
const MAX_MARKER_PREFIX: usize = RESPONSE_CLOSE.len() - 1;

/// Whether this stream carries structured reasoning or raw inline markers.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum MarkerMode {
    #[default]
    Unknown,
    /// Structured `reasoning_content` / `reasoning` / `reasoning_details` arrived.
    Protocol,
    /// Raw `<think>` / `</think>` markers were seen in `delta.content`.
    RawMarkers,
}

/// Coordinates auto-detection between structured reasoning and inline `<think>`
/// tags for one streaming completion.
#[derive(Default)]
pub(super) struct ThinkGate {
    mode: MarkerMode,
    splitter: MarkerSplitter,
}

impl ThinkGate {
    pub(super) fn new(prefilled_think: bool) -> Self {
        Self {
            splitter: MarkerSplitter {
                in_think: prefilled_think,
                allow_initial_open: prefilled_think,
                ..MarkerSplitter::default()
            },
            ..Self::default()
        }
    }

    /// Lock to structured protocol reasoning and flush any buffered partial tag.
    pub(super) fn lock_protocol(
        &mut self,
        content: &mut String,
        reasoning: &mut String,
        tx: Option<&mpsc::UnboundedSender<Delta>>,
    ) {
        if self.mode != MarkerMode::Unknown {
            return;
        }
        self.mode = MarkerMode::Protocol;
        let tail = self.splitter.finish();
        emit_split(tail, content, reasoning, tx);
    }

    /// Route a `delta.content` fragment into `content` and/or `reasoning`.
    pub(super) fn push_content(
        &mut self,
        text: &str,
        content: &mut String,
        reasoning: &mut String,
        tx: Option<&mpsc::UnboundedSender<Delta>>,
    ) {
        if self.mode == MarkerMode::Protocol {
            content.push_str(text);
            if let Some(tx) = tx {
                let _ = tx.send(Delta::Text(text.to_string()));
            }
            return;
        }
        let sp = self.splitter.feed(text);
        if self.splitter.saw_markers() {
            self.mode = MarkerMode::RawMarkers;
        }
        if sp.lenient_close && !content.is_empty() {
            reasoning.push_str(&std::mem::take(content));
        }
        emit_split(sp, content, reasoning, tx);
    }

    /// Flush any buffered partial marker at EOF.
    pub(super) fn finish(&mut self, content: &mut String, reasoning: &mut String) {
        let tail = self.splitter.finish();
        emit_split(tail, content, reasoning, None);
    }
}

fn emit_split(
    sp: MarkerSplit,
    content: &mut String,
    reasoning: &mut String,
    tx: Option<&mpsc::UnboundedSender<Delta>>,
) {
    if !sp.reasoning.is_empty() {
        reasoning.push_str(&sp.reasoning);
        if let Some(tx) = tx {
            let _ = tx.send(Delta::Reasoning(sp.reasoning));
        }
    }
    if !sp.content.is_empty() {
        content.push_str(&sp.content);
        if let Some(tx) = tx {
            let _ = tx.send(Delta::Text(sp.content));
        }
    }
}

/// Output produced by feeding one content delta through [`MarkerSplitter`].
#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct MarkerSplit {
    pub(super) reasoning: String,
    pub(super) content: String,
    /// True when a bare `</think>` arrived before any `<think>` (common when a
    /// local server's chat template pre-fills `<think>` in the prompt): any
    /// text already accumulated as content belongs in reasoning instead.
    pub(super) lenient_close: bool,
}

/// Incremental UTF-8-safe state machine that separates inline thinking tags
/// from visible content across arbitrary chunk boundaries.
#[derive(Default)]
pub(super) struct MarkerSplitter {
    in_think: bool,
    allow_initial_open: bool,
    saw_any_marker: bool,
    expect_response_open: bool,
    skip_leading_ws: bool,
    pending: String,
}

fn slice(s: &str, range: std::ops::Range<usize>) -> &str {
    s.get(range).unwrap_or_default()
}

fn tail(s: &str, from: usize) -> &str {
    s.get(from..).unwrap_or_default()
}

fn skip_ascii_ws(buf: &str, mut i: usize) -> usize {
    let bytes = buf.as_bytes();
    while bytes.get(i).is_some_and(|b| matches!(b, b' ' | b'\n' | b'\r' | b'\t')) {
        i += 1;
    }
    i
}

fn is_partial_marker_prefix(s: &str) -> bool {
    !s.is_empty() && MARKERS.iter().any(|m| m.len() > s.len() && m.starts_with(s))
}

fn partial_marker_cut(buf: &str, from: usize) -> usize {
    let mut start = from.max(buf.len().saturating_sub(MAX_MARKER_PREFIX));
    while start < buf.len() && !buf.is_char_boundary(start) {
        start += 1;
    }
    for (offset, _) in tail(buf, start).match_indices('<') {
        let p = start + offset;
        if is_partial_marker_prefix(tail(buf, p)) {
            return p;
        }
    }
    buf.len()
}

impl MarkerSplitter {
    fn advance_after_close(&mut self, buf: &str, i: usize) -> usize {
        let j = skip_ascii_ws(buf, i);
        let rest = tail(buf, j);
        if rest.starts_with(RESPONSE_OPEN) {
            let k = skip_ascii_ws(buf, j + RESPONSE_OPEN.len());
            self.skip_leading_ws = k == buf.len();
            return k;
        }
        self.expect_response_open = rest.is_empty() || is_partial_marker_prefix(rest);
        j
    }

    pub(super) fn feed(&mut self, text: &str) -> MarkerSplit {
        if text.is_empty() {
            return MarkerSplit::default();
        }
        let mut buf = String::with_capacity(self.pending.len() + text.len());
        buf.push_str(&self.pending);
        buf.push_str(text);
        self.pending.clear();

        let mut out = MarkerSplit::default();
        let mut seg_start = 0usize;
        let mut i = 0usize;
        if self.allow_initial_open {
            if buf.len() < THINK_OPEN.len() && THINK_OPEN.starts_with(&buf) {
                self.pending = buf;
                return out;
            }
            self.allow_initial_open = false;
            if buf.starts_with(THINK_OPEN) {
                self.saw_any_marker = true;
                i = THINK_OPEN.len();
                seg_start = i;
            }
        }
        if self.expect_response_open {
            self.expect_response_open = false;
            i = self.advance_after_close(&buf, 0);
            seg_start = i;
        } else if self.skip_leading_ws {
            i = skip_ascii_ws(&buf, 0);
            seg_start = i;
            self.skip_leading_ws = i == buf.len();
        }
        while i < buf.len() {
            let Some(offset) = tail(&buf, i).find('<') else {
                break;
            };
            i += offset;
            let rest = tail(&buf, i);
            if self.in_think {
                if rest.starts_with(THINK_CLOSE) {
                    out.reasoning.push_str(slice(&buf, seg_start..i));
                    self.in_think = false;
                    self.saw_any_marker = true;
                    i = self.advance_after_close(&buf, i + THINK_CLOSE.len());
                    seg_start = i;
                    continue;
                }
                i += 1;
                continue;
            }
            if rest.starts_with(THINK_OPEN) {
                out.content.push_str(slice(&buf, seg_start..i));
                self.in_think = true;
                self.saw_any_marker = true;
                i += THINK_OPEN.len();
                seg_start = i;
                continue;
            }
            if rest.starts_with(THINK_CLOSE) {
                if !self.saw_any_marker {
                    out.reasoning.push_str(slice(&buf, seg_start..i));
                    out.lenient_close = true;
                    self.saw_any_marker = true;
                    i = self.advance_after_close(&buf, i + THINK_CLOSE.len());
                    seg_start = i;
                } else {
                    i += THINK_CLOSE.len();
                }
                continue;
            }
            if rest.starts_with(RESPONSE_CLOSE) {
                out.content.push_str(slice(&buf, seg_start..i));
                i += RESPONSE_CLOSE.len();
                seg_start = i;
                continue;
            }
            i += 1;
        }
        let cut = partial_marker_cut(&buf, seg_start);
        if self.in_think {
            out.reasoning.push_str(slice(&buf, seg_start..cut));
        } else {
            out.content.push_str(slice(&buf, seg_start..cut));
        }
        if cut < buf.len() {
            self.pending = tail(&buf, cut).to_string();
        }
        out
    }

    pub(super) fn finish(&mut self) -> MarkerSplit {
        if self.pending.is_empty() {
            return MarkerSplit::default();
        }
        let mut out = MarkerSplit::default();
        if self.in_think {
            out.reasoning = std::mem::take(&mut self.pending);
        } else {
            out.content = std::mem::take(&mut self.pending);
        }
        out
    }

    pub(super) fn saw_markers(&self) -> bool {
        self.saw_any_marker
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fold_chunks(chunks: &[&str]) -> (String, String, bool) {
        let mut s = MarkerSplitter::default();
        let (mut content, mut reasoning, mut lenient) = (String::new(), String::new(), false);
        for c in chunks {
            let sp = s.feed(c);
            if sp.lenient_close && !content.is_empty() {
                reasoning.push_str(&std::mem::take(&mut content));
                lenient = true;
            } else if sp.lenient_close {
                lenient = true;
            }
            reasoning.push_str(&sp.reasoning);
            content.push_str(&sp.content);
        }
        let end = s.finish();
        reasoning.push_str(&end.reasoning);
        content.push_str(&end.content);
        (reasoning, content, lenient)
    }

    #[test]
    fn splits_think_and_response_tags_across_arbitrary_chunks() {
        let whole = "<think>step 1\nstep 2</think>\n<response>\nfinal answer\n</response>";
        let expected = fold_chunks(&[whole]);
        assert_eq!(expected.0, "step 1\nstep 2");
        assert_eq!(expected.1, "final answer\n");
        assert!(!expected.2);

        // Split every single character across chunks.
        let chars: Vec<String> = whole.chars().map(|c| c.to_string()).collect();
        let refs: Vec<&str> = chars.iter().map(String::as_str).collect();
        assert_eq!(fold_chunks(&refs), expected);
    }

    #[test]
    fn lenient_close_moves_pre_think_content_into_reasoning() {
        let (r, c, lenient) = fold_chunks(&["checking files", "</th", "ink>\n\nhere is the fix"]);
        assert_eq!(r, "checking files");
        assert_eq!(c, "here is the fix");
        assert!(lenient);
    }

    #[test]
    fn plain_text_with_angle_brackets_passes_through_unchanged() {
        let text = "if a < b && c > d { Vec<String> }";
        let (r, c, lenient) = fold_chunks(&["if a <", " b && c > d { Vec<", "String> }"]);
        assert!(r.is_empty());
        assert_eq!(c, text);
        assert!(!lenient);
    }
}
