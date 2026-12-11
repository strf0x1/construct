//! Human-readable rendering of a peer's session, reply text and wake lanes
//! for `construct hub session` and `construct hub status`.
//!
//! The design choice: rendering is pure over the hub's retained `session/update`
//! sequence so `SessionView` data types stay decoupled from CLI text layout.

use super::{Lane, SessionView};
use serde_json::Value;
use std::fmt::Write as _;

enum Part {
    Said { user: bool, text: String },
    Tool { id: String, title: String, status: String },
}

/// What the agent said after the latest user message: its reply to the
/// prompt that turn answered.
pub(crate) fn reply<'a>(updates: impl DoubleEndedIterator<Item = &'a Value>) -> String {
    let mut said: Vec<&str> = updates
        .rev()
        .take_while(|u| u["sessionUpdate"] != "user_message_chunk")
        .filter(|u| u["sessionUpdate"] == "agent_message_chunk")
        .filter_map(|u| u["content"]["text"].as_str())
        .collect();
    said.reverse();
    said.concat()
}

/// The transcript as text: user turns as `> …`, the agent's words as they
/// streamed, and one `[status] title` line per tool call at its last status.
pub(crate) fn transcript<'a>(updates: impl Iterator<Item = &'a Value>) -> String {
    let mut parts: Vec<Part> = vec![];
    for u in updates {
        let text = || u["content"]["text"].as_str().unwrap_or_default().to_string();
        let str_of = |k: &str| u[k].as_str().unwrap_or_default().to_string();
        match u["sessionUpdate"].as_str().unwrap_or_default() {
            kind @ ("user_message_chunk" | "agent_message_chunk") => {
                let user = kind == "user_message_chunk";
                match parts.last_mut() {
                    Some(Part::Said { user: u2, text: t }) if *u2 == user => t.push_str(&text()),
                    _ => parts.push(Part::Said { user, text: text() }),
                }
            }
            "tool_call" | "tool_call_update" => {
                let id = str_of("toolCallId");
                let known = parts.iter_mut().find_map(|p| match p {
                    Part::Tool { id: i, title, status } if *i == id => Some((title, status)),
                    _ => None,
                });
                match known {
                    Some((title, status)) => {
                        if u["title"].is_string() {
                            *title = str_of("title");
                        }
                        if u["status"].is_string() {
                            *status = str_of("status");
                        }
                    }
                    None => parts.push(Part::Tool { id, title: str_of("title"), status: str_of("status") }),
                }
            }
            _ => {}
        }
    }
    let mut out = String::new();
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let _ = match p {
            Part::Said { user: true, text } => write!(out, "> {}", text.trim_end()),
            Part::Said { user: false, text } => write!(out, "{text}"),
            Part::Tool { title, status, .. } => write!(out, "[{status}] {title}"),
        };
    }
    out
}

impl SessionView {
    /// Human-readable lines for `construct hub session`.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = String::new();
        let (link, kind) =
            (if self.attached { "attached" } else { "not attached" }, if self.wake { "wake lane" } else { "session" });
        let _ = writeln!(out, "{}: {link}, {kind} {}", self.peer, self.session.as_deref().unwrap_or("none yet"));
        if let Some(t) = &self.turn {
            let reason = t["stopReason"].as_str().map(|r| format!(" ({r})")).unwrap_or_default();
            let _ = writeln!(out, "turn {}: {}{reason}", t["turn"], t["state"].as_str().unwrap_or("?"));
        }
        if let Some(p) = &self.prompt {
            let _ = writeln!(out, "running: {p:?}");
        }
        if let Some(e) = &self.error {
            let _ = writeln!(out, "error: {e}");
        }
        if !self.transcript.is_empty() {
            let _ = writeln!(out, "\n{}\n", self.transcript);
        }
        let lane = match (self.wake, &self.session) {
            (true, Some(sid)) => format!(" --session {sid}"),
            _ => String::new(),
        };
        for (i, q) in self.questions.iter().enumerate() {
            let _ = writeln!(
                out,
                "question {}: {}  `construct hub answer {} <{}>{lane}`",
                i + 1,
                q.title,
                self.peer,
                q.options.join("|")
            );
        }
        if !self.lanes.is_empty() {
            let _ = writeln!(out, "wake lanes:");
            out.push_str(&lanes(&self.peer, &self.lanes, "  "));
        }
        out
    }
}

/// One line per lane, attention first in its words, with the command that
/// opens it; shared by `hub session` and `hub status`.
#[must_use]
pub fn lanes(peer: &str, lanes: &[Lane], indent: &str) -> String {
    let mut out = String::new();
    for l in lanes {
        let mark = match l.attention.as_deref() {
            Some("permission") => "! waiting for permission  ",
            Some("error") => "! ended in error  ",
            _ => "",
        };
        let stop = l.stop.as_deref().map(|s| format!(" ({s})")).unwrap_or_default();
        let _ = writeln!(
            out,
            "{indent}{}  turn {} {}{stop}  {mark}`construct hub session {peer} --session {}`",
            l.session, l.turn, l.state, l.session
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_transcript_merges_chunks_and_shows_each_tool_at_its_last_status() {
        let u = [
            json!({ "sessionUpdate": "user_message_chunk", "content": { "text": "read it" } }),
            json!({ "sessionUpdate": "agent_message_chunk", "content": { "text": "on " } }),
            json!({ "sessionUpdate": "agent_message_chunk", "content": { "text": "it" } }),
            json!({ "sessionUpdate": "tool_call", "toolCallId": "c1", "title": "read a.txt", "status": "in_progress" }),
            json!({ "sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed" }),
            json!({ "sessionUpdate": "agent_message_chunk", "content": { "text": "done" } }),
        ];
        assert_eq!(transcript(u.iter()), "> read it\non it\n[completed] read a.txt\ndone");
        assert_eq!(reply(u.iter()), "on itdone", "the reply is the agent's words after the prompt");
    }
}
