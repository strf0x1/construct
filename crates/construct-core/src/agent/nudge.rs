//! An answer with no tool call that is not an answer: it stopped at the
//! output limit, the provider ended the stream before it finished, it wrote a
//! tool call out as text (the provider failed to parse the model's own call
//! syntax), or it reasoned and then said nothing.
//! Ending the turn there loses the work, so the harness says what happened
//! and asks the model to go on, a bounded number of times a turn. A call
//! written as text is never parsed and run: the formats differ by model, and
//! a guessed call is worse than asking again. The nudge is its own event,
//! never a `User` row.

use super::{Agent, Event, Events};
use crate::llm::{Completion, Message, THINKING_LOOP};
use crate::tools::ToolKind;

/// Nudges a turn gets before such an answer ends it.
const MAX: u32 = 3;
/// How models spell a tool call when it leaks into text.
const CALL_MARKS: &[&str] =
    &["<|tool_call", "<tool_call>", "<function_call>", "<function=", "[TOOL_CALLS]", "<\u{ff5c}tool\u{2581}call"];

const VERIFY_TEXT: &str = "You edited files without running the project's test or check command since your last edit. Run the repository's verification command (tests/lint/check), fix any failures, then summarize.";

/// What a finished tool call means for `verify_edits` (#452), without matching
/// on tool names outside `tools/`.
#[derive(Clone, Copy, Debug)]
pub(super) struct ToolOutcome {
    pub(super) kind: ToolKind,
    pub(super) ok: bool,
    /// True when an `Execute` tool ran a non-inspection command whose pipeline
    /// succeeded (see `Output::verified`).
    pub(super) verified: bool,
    /// True when the workspace files changed while this call ran (catches shell
    /// edits such as `sed -i`, heredocs, or scripts).
    pub(super) mutated: bool,
}

/// Per-turn nudge state: retries on non-answers and whether an edit happened
/// after the last passing verification command (for opt-in `verify_edits`, #452).
#[derive(Default)]
pub(super) struct State {
    nudges: u32,
    edited_since_exec: bool,
    verified: bool,
}

impl State {
    pub(super) fn observe_tools(&mut self, outcomes: &[ToolOutcome]) {
        for &o in outcomes {
            if (o.kind == ToolKind::Edit && o.ok) || o.mutated {
                self.edited_since_exec = true;
            } else if o.kind == ToolKind::Execute && o.ok && o.verified {
                self.edited_since_exec = false;
            }
        }
    }
}

/// Why an answer without tool calls should not end the turn, and what to
/// tell the model. None for a real answer.
fn why(c: &Completion, max_tokens: Option<u64>) -> Option<(&'static str, &'static str)> {
    let content = c.message.content.as_deref().unwrap_or("").trim();
    let reasoning = c.message.reasoning.as_deref().unwrap_or("");
    let marked = |t: &str| {
        let unfenced = crate::llm::markup::without_fences(t);
        CALL_MARKS.iter().any(|m| unfenced.contains(m))
    };
    if c.finish_reason == THINKING_LOOP {
        Some((
            THINKING_LOOP,
            "Your reasoning got stuck in a repeating loop and was cut short. Do not repeat that thought. Act directly: call the next tool you need, or give a short final answer.",
        ))
    } else if c.finish_reason == "length" {
        if max_tokens.is_none() && matches!(c.usage.completion_tokens, 4096 | 8192 | 16384) {
            Some((
                "server_default_cap",
                "Your last message was cut off at a round output limit with no max_tokens sent, so the server's default output cap likely applied. Do not repeat it. Go on from where it stopped: reason briefly, then call a tool or give a short final answer.",
            ))
        } else {
            Some((
                "length",
                "Your last message was cut off at the output limit before it called a tool, so nothing in it ran. Do not repeat it. Go on from where it stopped: reason briefly, then call a tool or give a short final answer.",
            ))
        }
    } else if c.finish_reason.is_empty() {
        Some((
            "truncated",
            "Your last message was cut off before the provider finished it (the stream ended early), so it is not an answer. Do not repeat it. Go on from where it stopped: reason briefly, then call a tool or give a short final answer.",
        ))
    } else if marked(content) || (content.is_empty() && marked(reasoning)) {
        Some((
            "text_tool_call",
            "Your last message wrote a tool call out as text, so it did not run. Call the tool through the tool-calling interface, not in your message or your reasoning. If you are finished, give a short final answer.",
        ))
    } else if content.is_empty() && !reasoning.is_empty() {
        Some((
            "empty",
            "Your last message had reasoning but no answer and no tool call. Call a tool to go on, or if you are finished give a short final answer.",
        ))
    } else {
        None
    }
}

impl Agent {
    /// After an answer with no tool calls: whether the loop should ask the
    /// model again.
    pub(super) fn nudge(&mut self, c: &Completion, state: &mut State, max_tokens: Option<u64>, tx: &Events) -> bool {
        if let Some((why, text)) = why(c, max_tokens) {
            if state.nudges >= MAX {
                if why == "length" {
                    self.journal.emit(Event::Error { message: "the model hit its output limit mid-answer".into() }, tx);
                } else if why == "server_default_cap" {
                    self.journal.emit(
                        Event::Error { message: "the model hit the server's default output cap mid-answer".into() },
                        tx,
                    );
                } else if why == "truncated" {
                    self.journal
                        .emit(Event::Error { message: "the model's answer was cut off before it finished".into() }, tx);
                } else if why == THINKING_LOOP {
                    self.journal.emit(
                        Event::Error { message: "stopped: the model's reasoning kept repeating in a loop".into() },
                        tx,
                    );
                }
                return false;
            }
            state.nudges += 1;
            self.emit_nudge(why, text, tx);
            return true;
        }
        if self.cfg.verify_edits && state.edited_since_exec && !state.verified {
            state.verified = true;
            self.emit_nudge("unverified_edit", VERIFY_TEXT, tx);
            return true;
        }
        false
    }

    fn emit_nudge(&mut self, why: &str, text: &str, tx: &Events) {
        let message = Message::user(format!("<system-reminder>\n{text}\n</system-reminder>"));
        self.journal.emit(Event::Nudge { why: why.into(), message: message.clone() }, tx);
        self.context.push(message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::Usage;

    fn answer(finish: &str, content: &str) -> Completion {
        Completion {
            message: Message { content: Some(content.into()), ..Message::text("assistant", "") },
            usage: Usage::default(),
            finish_reason: finish.into(),
        }
    }

    #[test]
    fn an_empty_finish_reason_is_a_cut_stream_not_an_answer() {
        let (why, _) = why(&answer("", "Now add `tool_defs` to `agent/tools.rs`:"), None).unwrap();
        assert_eq!(why, "truncated");
    }

    #[test]
    fn stop_is_an_answer_and_length_is_not() {
        assert!(why(&answer("stop", "Changed x and y, and the tests pass."), None).is_none());
        assert_eq!(why(&answer("length", "half an answ"), None).unwrap().0, "length");
    }

    #[test]
    fn an_unset_cap_at_a_server_default_is_distinguished() {
        let mut c = answer("length", "half an answ");
        for tokens in [4096, 8192, 16384] {
            c.usage.completion_tokens = tokens;
            assert_eq!(why(&c, None).unwrap().0, "server_default_cap");
            assert_eq!(why(&c, Some(tokens)).unwrap().0, "length");
        }
        c.usage.completion_tokens = 123;
        assert_eq!(why(&c, None).unwrap().0, "length");
    }

    #[test]
    fn verify_edits_tracks_shell_mutations_and_requires_passing_verification() {
        let mut s = State::default();
        let edit = ToolOutcome { kind: ToolKind::Edit, ok: true, verified: false, mutated: false };
        let shell_edit = ToolOutcome { kind: ToolKind::Execute, ok: true, verified: true, mutated: true };
        let inspect = ToolOutcome { kind: ToolKind::Execute, ok: true, verified: false, mutated: false };
        let fail = ToolOutcome { kind: ToolKind::Execute, ok: false, verified: false, mutated: false };
        let pass = ToolOutcome { kind: ToolKind::Execute, ok: true, verified: true, mutated: false };

        s.observe_tools(&[edit]);
        assert!(s.edited_since_exec);
        // Failing command or read-only inspection must not clear.
        s.observe_tools(&[fail, inspect]);
        assert!(s.edited_since_exec);
        // Passing non-mutating verification clears.
        s.observe_tools(&[pass]);
        assert!(!s.edited_since_exec);
        // Shell edit sets it back even if the command itself exited 0.
        s.observe_tools(&[shell_edit]);
        assert!(s.edited_since_exec);
        // Passing verification clears again.
        s.observe_tools(&[pass]);
        assert!(!s.edited_since_exec);
    }
}
