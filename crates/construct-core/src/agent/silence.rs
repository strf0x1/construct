//! The silent-hops guard: catches non-reasoning models that wander through
//! tool call after tool call with zero visible text and zero diagnosis.
//!
//! The one design choice a reader must know: a hop carrying private reasoning
//! (`reasoning` or `reasoning_details`) is never silence—reasoning models
//! legitimately emit textless tool calls. Identical repeated rounds are
//! already handled by `loop_guard` (`max_repeats`, default 5); this guard
//! watches for `SILENT_HOP_LIMIT` (8) consecutive textless non-reasoning tool
//! rounds and asks for one or two lines of diagnosis before the next call.

use super::{Agent, Event, Events};
use crate::llm::Message;

const SILENT_HOP_LIMIT: u32 = 8;
const NOTES_PER_TURN: u32 = 3;

#[derive(Debug, Default)]
pub(super) struct Guard {
    silent: u32,
    notes: u32,
}

impl Guard {
    /// Observe one completed assistant turn. Returns `true` when the harness
    /// should ask the model for a brief diagnosis before its next tool call.
    pub(super) fn observe(&mut self, message: &Message, enabled: bool) -> bool {
        if !enabled || message.tool_calls.is_empty() {
            self.silent = 0;
            return false;
        }
        let reasoned =
            message.reasoning.as_deref().is_some_and(|r| !r.trim().is_empty()) || message.reasoning_details.is_some();
        let spoke = message.content.as_deref().is_some_and(|c| !c.trim().is_empty());
        if reasoned || spoke {
            self.silent = 0;
            return false;
        }
        self.silent += 1;
        if self.silent < SILENT_HOP_LIMIT {
            return false;
        }
        self.silent = 0;
        if self.notes >= NOTES_PER_TURN {
            return false;
        }
        self.notes += 1;
        true
    }
}

impl Agent {
    /// After a tool round that passed `guard_loop`: if a non-reasoning model
    /// has run `SILENT_HOP_LIMIT` consecutive tool rounds with no visible
    /// text, nudge it to state what it observed and what it will do next.
    pub(super) fn guard_silence(&mut self, guard: &mut Guard, message: &Message, tx: &Events) {
        if !guard.observe(message, self.cfg.max_repeats > 0) {
            return;
        }
        let reminder = format!(
            "Your last {SILENT_HOP_LIMIT} tool rounds had no accompanying text. Before your next tool call, write one or two lines stating what the latest result shows and what you will do differently."
        );
        let msg = Message::user(format!("<system-reminder>\n{reminder}\n</system-reminder>"));
        self.journal.emit(Event::Nudge { why: "silent_hops".into(), message: msg.clone() }, tx);
        self.context.push(msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::{FunctionCall, ToolCall};

    fn silent_call() -> Message {
        Message {
            tool_calls: vec![ToolCall {
                id: "c1".into(),
                kind: "function".into(),
                function: FunctionCall { name: "read".into(), arguments: "{}".into() },
                extra_content: None,
            }],
            ..Message::text("assistant", "")
        }
    }

    #[test]
    fn nudges_after_eight_silent_non_reasoning_hops_and_caps_per_turn() {
        let mut g = Guard::default();
        for _ in 0..7 {
            assert!(!g.observe(&silent_call(), true));
        }
        assert!(g.observe(&silent_call(), true), "8th silent hop triggers");
        // Reasoning or visible text resets the streak.
        for _ in 0..5 {
            assert!(!g.observe(&silent_call(), true));
        }
        let mut with_reasoning = silent_call();
        with_reasoning.reasoning = Some("thinking".into());
        assert!(!g.observe(&with_reasoning, true));
        for _ in 0..7 {
            assert!(!g.observe(&silent_call(), true));
        }
        assert!(g.observe(&silent_call(), true), "2nd trigger");
        for _ in 0..7 {
            assert!(!g.observe(&silent_call(), true));
        }
        assert!(g.observe(&silent_call(), true), "3rd trigger");
        for _ in 0..16 {
            assert!(!g.observe(&silent_call(), true), "capped at 3 notes per turn");
        }
    }
}
