//! Incremental state machine that separates inline thinking tags from visible
//! content across arbitrary chunk boundaries.
//!
//! The one choice a reader must know: a `<think>` after visible content is
//! quoted text, not a leaked reasoning block, and a `<response>` close is only
//! stripped inside the wrapper after a thought.

pub(super) const THINK_OPEN: &str = "<think>";
const THINK_CLOSE: &str = "</think>";
const RESPONSE_OPEN: &str = "<response>";
const RESPONSE_CLOSE: &str = "</response>";
const MARKERS: [&str; 4] = [THINK_OPEN, THINK_CLOSE, RESPONSE_OPEN, RESPONSE_CLOSE];
const MAX_MARKER_PREFIX: usize = RESPONSE_CLOSE.len() - 1;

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
    /// Visible content has started, or a thought block closed; a later
    /// `<think>` is quoted text, not a leaked reasoning block.
    started: bool,
    /// A literal `<think>` appeared inside content, so a later `</think>` is
    /// quoted text rather than the closing marker of a prefilled thought.
    literal_open: bool,
    /// Inside the optional `<response>...</response>` wrapper after a thought.
    in_response: bool,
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
    pub(super) fn prefilled(prefilled_think: bool) -> Self {
        Self { in_think: prefilled_think, allow_initial_open: prefilled_think, ..Self::default() }
    }

    fn advance_after_close(&mut self, buf: &str, i: usize) -> usize {
        let j = skip_ascii_ws(buf, i);
        let rest = tail(buf, j);
        if rest.starts_with(RESPONSE_OPEN) {
            let k = skip_ascii_ws(buf, j + RESPONSE_OPEN.len());
            self.skip_leading_ws = k == buf.len();
            self.in_response = true;
            return k;
        }
        self.in_response = false;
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
                    self.started = true;
                    i = self.advance_after_close(&buf, i + THINK_CLOSE.len());
                    seg_start = i;
                    continue;
                }
                i += 1;
                continue;
            }
            if rest.starts_with(THINK_OPEN) {
                let before = slice(&buf, seg_start..i);
                if !self.started && before.trim().is_empty() {
                    out.content.push_str(before);
                    self.in_think = true;
                    self.saw_any_marker = true;
                    i += THINK_OPEN.len();
                    seg_start = i;
                    continue;
                }
                self.literal_open = true;
                i += 1;
                continue;
            }
            if rest.starts_with(THINK_CLOSE) {
                if !self.saw_any_marker && !self.literal_open {
                    out.reasoning.push_str(slice(&buf, seg_start..i));
                    out.lenient_close = true;
                    self.saw_any_marker = true;
                    self.started = true;
                    i = self.advance_after_close(&buf, i + THINK_CLOSE.len());
                    seg_start = i;
                } else {
                    i += 1;
                }
                continue;
            }
            if rest.starts_with(RESPONSE_CLOSE) && self.in_response {
                out.content.push_str(slice(&buf, seg_start..i));
                self.in_response = false;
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
        if !self.started && out.content.chars().any(|c| !c.is_whitespace()) {
            self.started = true;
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
