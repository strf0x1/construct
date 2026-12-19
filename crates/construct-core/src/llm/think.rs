//! Streaming `<think>` / `</think>` tag splitter for OpenAI-compatible servers
//! that emit raw thinking tags in `delta.content` instead of a structured
//! `reasoning_content` field.
//!
//! The one design choice a reader must know: splitting is strictly opt-out once
//! structured reasoning arrives (`MarkerMode::Protocol`), and reasoning split
//! from raw tags leaves `Message::reasoning_field` as `None` so it is displayed
//! and journaled without inventing a wire field the server never sent (ADR 0044).

mod split;

use super::{Delta, markup};
use split::{MarkerSplit, MarkerSplitter};
use tokio::sync::mpsc;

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
        Self { splitter: MarkerSplitter::prefilled(prefilled_think), ..Self::default() }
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
                let _ = tx.send(Delta::Text(markup::restore(text).into_owned()));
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
        let shown = markup::restore(&sp.reasoning).into_owned();
        reasoning.push_str(&sp.reasoning);
        if let Some(tx) = tx {
            let _ = tx.send(Delta::Reasoning(shown));
        }
    }
    if !sp.content.is_empty() {
        let shown = markup::restore(&sp.content).into_owned();
        content.push_str(&sp.content);
        if let Some(tx) = tx {
            let _ = tx.send(Delta::Text(shown));
        }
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

    #[test]
    fn a_think_tag_after_visible_content_stays_text() {
        let quoted =
            "Here are the contents:\n```text\nInstall notes\n<think>\nStep 1: run it\n```\n\nThese steps are unsafe.";
        let whole = fold_chunks(&[quoted]);
        assert!(whole.0.is_empty(), "quoted tag became reasoning: {}", whole.0);
        assert_eq!(whole.1, quoted);
        let chars: Vec<String> = quoted.chars().map(|c| c.to_string()).collect();
        let refs: Vec<&str> = chars.iter().map(String::as_str).collect();
        assert_eq!(fold_chunks(&refs), whole);

        // A complete quoted pair is text too, and a response close outside a
        // response block is not stripped.
        let pair = "docs say <think>plan</think> and </response> verbatim";
        let (r, c, _) = fold_chunks(&[pair]);
        assert!(r.is_empty());
        assert_eq!(c, pair);
    }

    #[test]
    fn a_defused_marker_stays_text_even_at_the_start() {
        let line = "<\u{200b}think>\nStep 1\n</\u{200b}think>";
        let (r, c, _) = fold_chunks(&[line]);
        assert!(r.is_empty());
        assert_eq!(c, line);
    }
}
