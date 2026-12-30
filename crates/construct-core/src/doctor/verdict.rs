//! What a probe's replies mean. The one choice to know: these are pure
//! functions over numbers and finish reasons, so every verdict is tested
//! without a server.

use super::{Finding, Status};

/// Fewer tokens than this for the long text says the server's counts do not
/// follow the messages, so nothing can be read from them.
const COUNTED: u64 = 50;

/// Whether a text reached the prompt, by the tokens it added. `control` is
/// what the same text added in a user message; `None` when that is too little
/// to compare with.
pub(super) fn arrived(without: u64, with: u64, control: u64) -> Option<bool> {
    (control >= COUNTED).then(|| with.saturating_sub(without) * 2 >= control)
}

/// Past reasoning sent back, alone and followed by a reminder.
pub(super) fn reasoning(plain: Option<bool>, nudged: Option<bool>) -> Finding {
    let (status, detail) = match (plain, nudged) {
        (Some(true), Some(true)) => (Status::Ok, "past reasoning reaches the model"),
        (Some(true), Some(false)) => (
            Status::Warn,
            "past reasoning is dropped once any user message follows, so each reminder construct adds mid-turn loses it and breaks the cached prompt",
        ),
        (Some(false), _) => {
            (Status::Warn, "past reasoning is dropped: the model loses its train of thought between tool calls")
        }
        _ => (Status::Unknown, "the server's token counts do not show it"),
    };
    Finding::new("reasoning", status, detail)
}

/// Past tool-call arguments.
pub(super) fn history(args: Option<bool>) -> Finding {
    let (status, detail) = match args {
        Some(true) => (Status::Ok, "past tool calls reach the model"),
        Some(false) => (Status::Fail, "past tool calls are dropped: the model cannot see what it already did"),
        None => (Status::Unknown, "the server's token counts do not show it"),
    };
    Finding::new("history", status, detail)
}

/// A tool call written until the output cap. `capped` is whether a session
/// sends a cap, which lets construct notice the cut without the server.
pub(super) fn cut_off(called: bool, finish: &str, completion: u64, limit: u64, capped: bool) -> Finding {
    let f = |status, detail: &str| Finding::new("cut-off", status, detail);
    if !called {
        return f(Status::Unknown, "the model did not make the long call this needs");
    }
    match finish {
        "length" => f(Status::Ok, "a tool call cut off at the output limit is reported as cut off"),
        _ if completion < limit => f(Status::Unknown, "the model finished the call before the output limit"),
        _ if capped => f(
            Status::Ok,
            "a cut-off tool call is reported as finished, but construct catches it because max_tokens is set",
        ),
        _ => f(
            Status::Warn,
            "a cut-off tool call is reported as finished: half a file can be written as if it were whole",
        )
        .suggest("max_tokens = 16384"),
    }
}

/// Prompt reuse: cached tokens on the second turn against the first turn's
/// prompt, and on a prompt whose first line changed.
pub(super) fn cache(first_prompt: u64, warm: u64, changed: u64) -> Finding {
    let share = |n: u64| (n * 100).checked_div(first_prompt).unwrap_or(0).min(100);
    let (warm, changed) = (share(warm), share(changed));
    let (status, detail) = match warm {
        0 => (Status::Unknown, "no cached tokens reported: the server reuses nothing, or does not say".to_string()),
        _ if changed * 2 >= warm => (
            Status::Unknown,
            format!("{changed}% reported as reused after the first line changed, so the counts are not to be trusted"),
        ),
        70.. => (Status::Ok, format!("{warm}% of the prompt reused on the next turn")),
        _ => (
            Status::Warn,
            format!("only {warm}% of the prompt reused on the next turn; the rest is read again every step"),
        ),
    };
    Finding::new("cache", status, detail)
}

/// Asked not to think: with the configured fields, then (when tried) with the
/// chat-template switch. `true` means it still did.
pub(super) fn thinking(configured: bool, template: Option<bool>) -> Finding {
    match (configured, template) {
        (false, _) => Finding::new("thinking", Status::Ok, "thinking turns off when asked"),
        (true, Some(false)) => {
            Finding::new("thinking", Status::Warn, "thinking turns off only through the chat template")
                .suggest("template_thinking = true")
        }
        (true, _) => Finding::new(
            "thinking",
            Status::Warn,
            "thinking cannot be turned off, so summaries spend part of their output limit on it",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_arrived_when_it_cost_about_what_it_costs_a_user() {
        // Measured on 2026-12-30: qengine qwen4, then maya mistral-5-nano.
        assert_eq!(arrived(282, 642, 361), Some(true));
        assert_eq!(arrived(164, 164, 361), Some(false));
        assert_eq!(arrived(164, 170, 361), Some(false), "a few tokens of markup are not the text");
        assert_eq!(arrived(0, 0, 0), None, "a server that states no usage");
    }

    #[test]
    fn reasoning_dropped_only_after_a_reminder_is_told_apart() {
        let status = |a, b| reasoning(a, b).status;
        assert_eq!(status(Some(true), Some(true)), Status::Ok);
        assert_eq!(status(Some(true), None), Status::Unknown);
        assert_eq!(status(None, None), Status::Unknown);
        assert_eq!(status(Some(false), Some(false)), Status::Warn);
        assert!(reasoning(Some(true), Some(false)).detail.contains("reminder"));
    }

    #[test]
    fn a_cut_reported_as_finished_needs_a_cap() {
        let f = cut_off(true, "tool_calls", 700, 700, false);
        assert_eq!((f.status, f.suggest), (Status::Warn, Some("max_tokens = 16384")));
        assert_eq!(cut_off(true, "tool_calls", 700, 700, true).status, Status::Ok);
        assert_eq!(cut_off(true, "length", 700, 700, false).status, Status::Ok);
        assert_eq!(cut_off(true, "tool_calls", 90, 700, false).status, Status::Unknown);
        assert_eq!(cut_off(false, "stop", 700, 700, false).status, Status::Unknown);
    }

    #[test]
    fn cache_reuse_is_believed_only_when_the_control_misses() {
        assert_eq!(cache(8131, 8131, 0).status, Status::Ok);
        assert_eq!(cache(8131, 2000, 0).status, Status::Warn);
        assert_eq!(cache(8131, 8131, 8000).status, Status::Unknown);
        assert_eq!(cache(8131, 0, 0).status, Status::Unknown);
        assert_eq!(cache(0, 0, 0).status, Status::Unknown);
    }
}
