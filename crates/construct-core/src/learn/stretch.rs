//! What one learning pass reviews: the messages nobody has reviewed yet, and
//! the request that opened the session. A long session is reviewed in
//! stretches and a digest keeps only the newest part of each, so the request
//! travels beside the messages: without it a reflection sees steps and not
//! what they were for (ADR 0106).

use crate::llm::Message;
use std::fmt::Write as _;

/// A request longer than this is mostly pasted material.
const REQUEST_CHARS: usize = 2_000;

pub struct Stretch {
    /// The session's first user message, without injected reminders.
    pub request: String,
    pub messages: Vec<Message>,
}

impl Stretch {
    /// `session` is the whole conversation so far; `messages` the part of it
    /// to review.
    pub fn new(session: &[Message], messages: Vec<Message>) -> Self {
        let request = session
            .iter()
            .filter(|m| m.role == "user")
            .filter_map(|m| m.content.as_deref()?.split("<system-reminder>").next())
            .map(str::trim)
            .find(|t| !t.is_empty())
            .unwrap_or_default();
        Self { request: request.to_string(), messages }
    }

    /// The digest, opened by the session's request when the digest itself
    /// doesn't hold it. `max_chars` covers both.
    pub(super) fn digest(&self, max_chars: usize) -> String {
        let whole = digest(&self.messages, max_chars);
        if self.request.is_empty() || whole.contains(&format!("USER: {}", self.request)) {
            return whole;
        }
        let head = format!(
            "USER (the request that opened this session): {}\n\n",
            crate::text::truncate(&self.request, REQUEST_CHARS)
        );
        let rest = digest(&self.messages, max_chars.saturating_sub(head.len()));
        head + &rest
    }
}

/// Render messages as compact text: tool outputs clipped, newest kept when
/// the whole thing exceeds `max_chars`.
pub(super) fn digest(messages: &[Message], max_chars: usize) -> String {
    let mut parts: Vec<String> = Vec::new();
    for m in messages {
        let mut s = String::new();
        match m.role.as_str() {
            "system" => continue,
            "user" => {
                let _ = write!(s, "USER: {}", m.content.as_deref().unwrap_or(""));
            }
            "assistant" => {
                if let Some(c) = &m.content {
                    let _ = write!(s, "ASSISTANT: {c}");
                }
                for c in &m.tool_calls {
                    let _ = write!(
                        s,
                        "\nTOOL CALL {}: {}",
                        c.function.name,
                        crate::text::truncate(&c.function.arguments, 600)
                    );
                }
            }
            "tool" => {
                let _ = write!(s, "TOOL RESULT: {}", crate::text::truncate(m.content.as_deref().unwrap_or(""), 400));
            }
            _ => continue,
        }
        parts.push(s);
    }
    let mut total = 0;
    let mut keep = Vec::new();
    for p in parts.iter().rev() {
        total += p.len() + 2;
        if total > max_chars {
            keep.push("[… earlier conversation omitted …]".to_string());
            break;
        }
        keep.push(p.clone());
    }
    keep.reverse();
    keep.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Vec<Message> {
        let mut m =
            vec![Message::system("sys"), Message::user("upgrade the peers\n<system-reminder>x</system-reminder>")];
        m.extend((0..50).map(|i| Message::text("assistant", format!("step {i} {}", "x".repeat(100)))));
        m
    }

    #[test]
    fn a_digest_that_drops_the_request_opens_with_it_and_stays_in_budget() {
        let all = session();
        let d = Stretch::new(&all, all.clone()).digest(1_000);
        assert!(d.starts_with("USER (the request that opened this session): upgrade the peers\n"), "{d}");
        assert!(d.contains("earlier conversation omitted") && d.contains("step 49"), "{d}");
        assert!(d.len() <= 1_050, "the marker is the only thing over budget: {}", d.len());
    }

    #[test]
    fn a_later_stretch_still_says_what_the_session_was_for() {
        let all = session();
        let d = Stretch::new(&all, all[40..].to_vec()).digest(40_000);
        assert!(d.contains("upgrade the peers") && !d.contains("omitted"), "{d}");
    }

    #[test]
    fn a_digest_that_holds_the_request_is_left_alone() {
        let all = session();
        assert_eq!(Stretch::new(&all, all.clone()).digest(40_000), digest(&all, 40_000));
    }
}
