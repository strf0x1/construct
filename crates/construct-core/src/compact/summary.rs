//! The summarizer's request: a fixed system prompt and a transcript of the
//! rounds being replaced. The transcript always leads with the previous
//! summary, if any, so a second cut builds on the first instead of losing it;
//! the rest is filled newest first within the summarizer's own budget.

use super::{Cut, Summary, apply, apply_elide, rounds};
use crate::llm::Message;
use crate::text::truncate;
use std::fmt::Write;

pub(super) const SUMMARY_HEAD: &str = "<system-reminder>\nThe conversation so far was compacted to fit the context window. Summary of the earlier work:\n\n";
pub(super) const SUMMARY_TAIL: &str = "\n</system-reminder>";
pub(super) const REQUEST_HEAD: &str = "\n\nThe request being worked on (verbatim):\n\n";
pub(super) const FILLER: &str = "Understood; continuing from that summary.";

/// Output tokens the summarizer may spend beyond the summary itself:
/// reasoning models think before they write.
const REASONING_HEADROOM: u64 = 8192;

/// Tokens a summary is assumed to take while planning, before it exists.
pub fn allowance(budget: u64) -> u64 {
    (budget / 10).min(4000)
}

/// The summarizer's output limit: the allowance plus reasoning headroom,
/// but never more than a quarter of the budget. A small model ignores "keep
/// it under N words", and a summary the size of the window grows the prompt
/// it was meant to shrink; one cut off here is refused and the cut stubs.
pub fn max_tokens(budget: u64) -> u32 {
    (allowance(budget) + REASONING_HEADROOM).min(budget / 4) as u32
}

pub const SYSTEM: &str = "You compact an agent's working context. The agent continues the task from your summary alone: the messages you are shown are removed from its context. Write these sections in Markdown, dense, no preamble:\n\
## Goal\nThe user's request and what counts as done. Copy every constraint and exact value the user gave (names, versions, numbers, paths, flags) verbatim.\n\
## Progress\nWhat has been done, in order. Every file created or changed, and its current state.\n\
## Facts\nWhat the agent found and will need again: exact identifiers, values, error messages, commands that worked, file locations and line numbers.\n\
## Open\nWhat failed or is unresolved, and why.\n\
## Next\nThe immediate next steps.\n\
If the transcript starts with an earlier summary, carry everything in it forward into yours; it is the only record of that work.";

/// Per-message caps: tool output is where the facts are, so it gets the most.
const TEXT_MAX: usize = 4000;
const ARGS_MAX: usize = 1000;
const RESULT_MAX: usize = 2000;

/// The user message for the summarizer over `msgs` (the rounds being
/// replaced), at most `max_chars`.
pub fn request(msgs: &[Message], max_chars: usize) -> String {
    let (prior, rest) = match msgs.first() {
        Some(m) if is_summary(m) => {
            let c = m.content.as_deref().unwrap_or("");
            (Some(format!("EARLIER SUMMARY:\n{}", c.trim_start_matches(SUMMARY_HEAD))), &msgs[1..])
        }
        _ => (None, msgs),
    };
    let mut budget = max_chars.saturating_sub(prior.as_ref().map_or(0, String::len));
    let mut parts: Vec<String> = vec![];
    let mut omitted = 0;
    for m in rest.iter().rev() {
        let p = render(m);
        if p.is_empty() {
            continue;
        }
        if p.len() + 2 > budget {
            omitted = rest.len() - parts.len();
            break;
        }
        budget -= p.len() + 2;
        parts.push(p);
    }
    if omitted > 0 {
        parts.push(format!("[… {omitted} earlier messages omitted …]"));
    }
    parts.extend(prior);
    parts.reverse();
    parts.join("\n\n")
}

fn render(m: &Message) -> String {
    let mut s = String::new();
    match m.role.as_str() {
        "user" => {
            let _ = write!(s, "USER: {}", truncate(m.content.as_deref().unwrap_or(""), TEXT_MAX));
        }
        "assistant" => {
            if let Some(c) = m.content.as_deref().filter(|c| !c.trim().is_empty()) {
                let _ = write!(s, "ASSISTANT: {}", truncate(c, TEXT_MAX));
            }
            for c in &m.tool_calls {
                let _ = write!(s, "\nCALL {} {}: {}", c.id, c.function.name, truncate(&c.function.arguments, ARGS_MAX));
            }
        }
        "tool" => {
            let id = m.tool_call_id.as_deref().unwrap_or("");
            let _ = write!(s, "RESULT {id}: {}", truncate(m.content.as_deref().unwrap_or(""), RESULT_MAX));
        }
        _ => {}
    }
    s.trim().to_string()
}

pub(super) fn summary_message(text: &str, request: Option<&str>) -> String {
    let mut s = format!("{SUMMARY_HEAD}{}{SUMMARY_TAIL}", text.trim());
    if let Some(r) = request {
        s.push_str(REQUEST_HEAD);
        s.push_str(r);
    }
    s
}

pub(super) fn is_summary(m: &Message) -> bool {
    m.role == "user" && m.content.as_deref().is_some_and(|c| c.starts_with(SUMMARY_HEAD))
}

/// The body of an earlier summary message, stripped of its wrapper and pinned
/// request (the request is pinned separately by `pinned_request`).
pub(super) fn strip_summary_body(m: &Message) -> Option<&str> {
    if !is_summary(m) {
        return None;
    }
    let body = m.content.as_deref()?.strip_prefix(SUMMARY_HEAD)?;
    let body = body.split_once(REQUEST_HEAD).map_or(body, |(before, _)| before);
    Some(body.strip_suffix(SUMMARY_TAIL).unwrap_or(body).trim())
}

/// The first index a new summary would have to cover: past the system prompt
/// and any previous summary and its filler.
pub(super) fn first_unsummarized(msgs: &[Message]) -> usize {
    match msgs.get(1) {
        Some(m) if is_summary(m) => {
            if msgs.get(2).is_some_and(|m| m.role == "assistant" && m.content.as_deref() == Some(FILLER)) {
                3
            } else {
                2
            }
        }
        _ => 1,
    }
}

/// The latest user request, if it falls in `1..upto`, verbatim. A previous
/// summary carries its pinned request forward.
pub(super) fn pinned_request(msgs: &[Message], upto: usize) -> Option<String> {
    let req = |m: &Message| is_summary(m) || m.content.as_deref().is_none_or(|c| !c.starts_with("<system-reminder>"));
    let (i, m) = msgs.iter().enumerate().rev().find(|(_, m)| m.role == "user" && req(m))?;
    if i >= upto {
        return None;
    }
    let c = m.content.clone().unwrap_or_default();
    if is_summary(m) { c.split_once(REQUEST_HEAD).map(|(_, r)| r.to_string()) } else { Some(c) }
}

pub const FORK_PREFIX: &str = "Summarize the conversation above";

/// The user message appended to a full-prefix compaction fork: instructs
/// plain-text-only output (no tool calls) and explicitly names any earlier
/// `<system-reminder>` summary so its facts carry forward.
pub fn fork_instruction(words: u64) -> String {
    format!(
        "{FORK_PREFIX}; it is being compacted to fit the context window. \
         Do NOT call any tools; reply with the Markdown summary text only. \
         If the first <system-reminder> message after the system prompt is an earlier summary, \
         it is the only record of work already removed: carry every fact, value, path, id and \
         answer from it into yours.\n\n{SYSTEM}\n\nKeep it under {words} words."
    )
}

/// Build the cut for a forked summary that read the entire live conversation
/// `1..msgs.len()`. Starts at `preferred_upto` (keeping recent rounds verbatim)
/// and, if the actual summary text + kept tail still exceeds `target`, trims
/// redundant kept rounds up to `msgs.len()` so a verbose summary never strands
/// the session above the compaction threshold.
pub fn fit_fork_cut(
    msgs: &[Message],
    elide: &[String],
    text: String,
    preferred_upto: usize,
    size: &dyn Fn(&[Message]) -> u64,
    target: u64,
) -> Cut {
    let elided = apply_elide(msgs, elide);
    let mut candidates: Vec<usize> = rounds(&elided).into_iter().filter(|&i| i >= preferred_upto).collect();
    if candidates.first().copied() != Some(preferred_upto) {
        candidates.insert(0, preferred_upto);
    }
    if candidates.last().copied() != Some(msgs.len()) {
        candidates.push(msgs.len());
    }
    let mut best: Option<(Cut, u64)> = None;
    for upto in candidates {
        if upto <= 1 || upto > msgs.len() {
            continue;
        }
        let cut = Cut {
            elide: elide.to_vec(),
            summary: Some(Summary { upto, text: text.clone(), request: pinned_request(&elided, upto) }),
        };
        let after = size(&apply(msgs.to_vec(), &cut));
        if best.as_ref().is_none_or(|(_, b)| after < *b) {
            best = Some((cut, after));
        }
        if after <= target {
            break;
        }
    }
    best.map(|(c, _)| c).unwrap_or_else(|| Cut {
        elide: elide.to_vec(),
        summary: Some(Summary { upto: preferred_upto, text, request: pinned_request(&elided, preferred_upto) }),
    })
}

#[cfg(test)]
mod limit_tests {
    use super::*;

    #[test]
    fn the_summarizer_never_gets_more_output_than_a_quarter_of_the_budget() {
        assert_eq!(super::max_tokens(7168), 1792, "8k: a quarter of the budget, not 8192 + allowance");
        assert_eq!(super::max_tokens(28_672), 7168);
        assert_eq!(super::max_tokens(122_880), 4000 + 8192, "128k: allowance and headroom, as before");
    }

    #[test]
    fn fit_fork_cut_trims_redundant_kept_rounds_when_summary_is_verbose() {
        let mut msgs = vec![Message::system("sys"), Message::user("solve the task")];
        for i in 0..6 {
            msgs.push(Message::text("assistant", format!("round {i} {}", "a".repeat(400))));
            msgs.push(Message::tool(&format!("c{i}"), "ok"));
        }
        let size = |m: &[Message]| m.iter().filter_map(|x| x.content.as_deref()).map(|c| c.len() as u64).sum();
        // A verbose 1,500-char summary: keeping 4 rounds would exceed target 2,000,
        // so fit_fork_cut trims kept rounds until the post-cut size fits.
        let preferred_upto = 6; // keeps 4 rounds (8 msgs)
        let cut = fit_fork_cut(&msgs, &[], "s".repeat(1500), preferred_upto, &size, 2000);
        let s = cut.summary.as_ref().expect("summary cut");
        assert!(s.upto > preferred_upto, "trimmed redundant rounds: upto={}", s.upto);
        let after = apply(msgs, &cut);
        assert!(size(&after) <= 2000, "post-cut size {} <= target 2000", size(&after));
        assert!(after[1].content.as_deref().unwrap().ends_with("solve the task"));
    }
}
