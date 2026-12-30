//! A reply that was cut off while the model was still writing a tool call.
//!
//! The one choice a reader must know: the last call of such a reply never
//! runs, even when its arguments parse (ADR 0107). Argument repair closes an
//! open string, and a server that converts the model's own call syntax to JSON
//! may close it itself, so half a file or half a script looks like a whole one.
//! Calls before the last were finished before the cut, and run.

use crate::llm::Completion;

/// The journal's `tool_end` code for a call refused here.
pub(super) const CODE: &str = "cut_off";

const LENGTH: &str = "Error: not run: your message hit the output limit before this call was finished, so its arguments are incomplete and nothing in it ran. Do not send the same call again: it would be cut off at the same place. Reason briefly and split the work into smaller calls, each well under the limit.";
const STREAM: &str = "Error: not run: the provider's stream ended before this call was finished, so its arguments may be incomplete and nothing in it ran. Send the call again.";

/// What the model is told in place of its last call's result, when the reply
/// was cut off. A server that reports another finish reason but spent the
/// whole `max_tokens` was cut off too.
pub(super) fn refusal(c: &Completion, max_tokens: Option<u64>) -> Option<&'static str> {
    let spent = max_tokens.is_some_and(|m| m > 0 && c.usage.completion_tokens >= m);
    match c.finish_reason.as_str() {
        "" => Some(STREAM),
        "length" => Some(LENGTH),
        _ if spent => Some(LENGTH),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::{Message, Usage};

    fn refused(finish: &str, completion_tokens: u64, max_tokens: Option<u64>) -> Option<&'static str> {
        let usage = Usage { completion_tokens, ..Usage::default() };
        refusal(
            &Completion { message: Message::text("assistant", ""), usage, finish_reason: finish.into() },
            max_tokens,
        )
    }

    #[test]
    fn a_cut_reply_is_told_apart_from_a_finished_one() {
        assert_eq!(refused("tool_calls", 10, Some(100)), None);
        assert_eq!(refused("tool_calls", 10, None), None);
        assert_eq!(refused("stop", 0, Some(100)), None);
        assert_eq!(refused("length", 0, None), Some(LENGTH));
        assert_eq!(refused("tool_calls", 100, Some(100)), Some(LENGTH));
        assert_eq!(refused("", 10, None), Some(STREAM));
    }
}
