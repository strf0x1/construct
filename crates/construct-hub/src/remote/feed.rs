//! Structured event feed for one remote session (interactive or wake lane).
//!
//! The design choice: the hub negotiates construct's lossless ACP event stream
//! (`events: true`) for live turns and still receives standard `session/update`
//! notifications during `session/load` replay (or from non-lossless peers).
//! Both fold into one bounded `(seq, Event)` buffer with an `epoch` bumped on
//! reset, so a TUI can fetch tiny incremental deltas and reuse its native
//! `Transcript` widget without syncing SQLite journals across machines.

use super::activity::Tracker;
use crate::view::{Activity, EventFeed, FeedCursor};
use construct_core::acp::map;
use construct_core::blobs::Blobs;
use construct_core::event::Event;
use construct_core::tools::{OutputKind, ToolKind};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::LazyLock;

/// Most UI events kept per session; the oldest drop first.
const MAX_EVENTS: usize = 2048;

pub(crate) struct Feed {
    epoch: u64,
    seq: u64,
    events: VecDeque<(u64, Event)>,
    /// True right after `show_prompt` recorded a prompt locally, so the
    /// echoing `Event::Submitted` from the peer is not duplicated.
    shown_prompt: Option<String>,
    tracker: Tracker,
}

impl Default for Feed {
    fn default() -> Self {
        Self { epoch: 1, seq: 0, events: VecDeque::new(), shown_prompt: None, tracker: Tracker::default() }
    }
}

impl Feed {
    /// Start over (before a `session/load` replay or a fresh `session/new`).
    pub(crate) fn reset(&mut self) {
        self.epoch = self.epoch.saturating_add(1);
        self.seq = 0;
        self.events.clear();
        self.shown_prompt = None;
        self.tracker.clear();
    }

    pub(crate) fn clear_activity(&mut self) {
        self.tracker.clear();
    }

    pub(crate) fn activity(&self) -> Option<Activity> {
        self.tracker.snapshot()
    }

    /// Record a prompt sent by the hub right away, before the peer echoes it.
    pub(crate) fn show_prompt(&mut self, text: &str) {
        let already = matches!(self.events.back(), Some((_, Event::Submitted(s))) if s.text == text);
        if !already {
            self.push(Event::submitted(text));
        }
        self.shown_prompt = Some(text.to_string());
        self.tracker.start();
    }

    /// Fold one lossless `_com.sprawlcommons/construct/event` payload.
    /// Returns any synthetic `session/update` values to keep the hub's legacy
    /// text transcript and `Answered.reply` in sync.
    pub(crate) fn push_event(&mut self, ev: Event) -> Vec<Value> {
        let legacy = event_to_updates(&ev);
        self.tracker.on_event(&ev);
        match &ev {
            Event::Submitted(sub) => {
                if self.shown_prompt.take().as_deref() == Some(sub.text.as_str()) {
                    return legacy;
                }
                self.push(ev);
            }
            Event::TurnStart | Event::Route { .. } | Event::Opened => {
                self.push(ev);
            }
            // Keep UI-facing events; drop bulky model/internal records.
            Event::Reasoning { .. }
            | Event::Text { .. }
            | Event::ToolPending { .. }
            | Event::ToolStart { .. }
            | Event::ToolOutput { .. }
            | Event::ChildToolStart(_)
            | Event::ChildTool(_)
            | Event::ToolEnd { .. }
            | Event::Usage { .. }
            | Event::Model { .. }
            | Event::Compacted { .. }
            | Event::TurnEnd { .. }
            | Event::Error { .. }
            | Event::Recovered { .. }
            | Event::JobStart(_)
            | Event::JobEnd(_)
            | Event::WakeReceived(_)
            | Event::WakesDelivered(_)
            | Event::LearnUsage(_) => {
                self.shown_prompt = None;
                self.push(ev);
            }
            _ => {}
        }
        legacy
    }

    /// Fold one standard ACP `session/update` (from `session/load` replay or a
    /// non-lossless peer) into equivalent `Event`s.
    pub(crate) fn push_update(&mut self, u: &Value) {
        self.shown_prompt = None;
        let text = || u["content"]["text"].as_str().unwrap_or_default().to_string();
        match u["sessionUpdate"].as_str().unwrap_or_default() {
            "user_message_chunk" => {
                let t = text();
                if let Some((_, Event::Submitted(sub))) = self.events.back_mut() {
                    sub.text.push_str(&t);
                    self.seq += 1;
                    if let Some((seq, _)) = self.events.back_mut() {
                        *seq = self.seq;
                    }
                } else {
                    self.push(Event::submitted(t));
                }
            }
            "agent_message_chunk" => self.push(Event::Text { text: text() }),
            "agent_thought_chunk" => self.push(Event::Reasoning { text: text() }),
            "tool_call" => {
                let id = u["toolCallId"].as_str().unwrap_or_default().to_string();
                let title = u["title"].as_str().unwrap_or_default();
                let name = title.split_whitespace().next().unwrap_or("tool").to_string();
                let args = tool_args(u, title);
                self.push(Event::ToolStart { id: id.clone(), name: name.clone(), args });
                let status = u["status"].as_str().unwrap_or_default();
                if matches!(status, "completed" | "failed") {
                    let output = extract_content(u);
                    let kind = infer_output_kind(&name, &output);
                    self.push(Event::ToolEnd {
                        id,
                        name,
                        ok: status == "completed",
                        output,
                        ms: 0,
                        kind,
                        data: None,
                        code: None,
                        images: vec![],
                    });
                }
            }
            "tool_call_update" => {
                let status = u["status"].as_str().unwrap_or_default();
                if matches!(status, "completed" | "failed") {
                    let id = u["toolCallId"].as_str().unwrap_or_default().to_string();
                    let name = self.tool_name(&id).unwrap_or_default();
                    let output = extract_content(u);
                    let kind = infer_output_kind(&name, &output);
                    self.push(Event::ToolEnd {
                        id,
                        name,
                        ok: status == "completed",
                        output,
                        ms: 0,
                        kind,
                        data: None,
                        code: None,
                        images: vec![],
                    });
                }
            }
            _ => {}
        }
    }

    /// Return either the incremental delta after `since`, or a full snapshot when
    /// the epoch changed or the cursor fell behind the ring buffer.
    pub(crate) fn slice(&self, since: Option<FeedCursor>) -> EventFeed {
        if let Some(c) = since
            && c.epoch == self.epoch
        {
            if c.seq >= self.seq {
                return EventFeed { epoch: self.epoch, seq: self.seq, full: false, events: vec![] };
            }
            let covered = self.events.front().is_none_or(|(first, _)| *first <= c.seq.saturating_add(1));
            if covered {
                let events = self
                    .events
                    .iter()
                    .filter(|(s, _)| *s > c.seq)
                    .filter_map(|(_, e)| serde_json::to_value(e).ok())
                    .collect();
                return EventFeed { epoch: self.epoch, seq: self.seq, full: false, events };
            }
        }
        let events = self.events.iter().filter_map(|(_, e)| serde_json::to_value(e).ok()).collect();
        EventFeed { epoch: self.epoch, seq: self.seq, full: true, events }
    }

    fn push(&mut self, ev: Event) {
        self.seq += 1;
        if self.events.len() == MAX_EVENTS {
            self.events.pop_front();
        }
        self.events.push_back((self.seq, ev));
    }

    fn tool_name(&self, id: &str) -> Option<String> {
        self.events.iter().rev().find_map(|(_, e)| match e {
            Event::ToolStart { id: tid, name, .. } if tid == id => Some(name.clone()),
            _ => None,
        })
    }
}

/// A store that holds nothing: the hub never keeps a peer's image bytes, so an
/// image reference arriving here reads as absent and stays text.
static EMPTY_BLOBS: LazyLock<Blobs> = LazyLock::new(|| Blobs::at(PathBuf::from("/nonexistent-construct-hub")));

/// Convert a lossless `Event` into the `session/update` values `view::transcript`
/// and `view::reply` expect.
fn event_to_updates(ev: &Event) -> Vec<Value> {
    if let Some(u) = map::update(ev, &|_| ToolKind::Other, &EMPTY_BLOBS) {
        return vec![u];
    }
    match ev {
        Event::Submitted(sub) => {
            vec![json!({ "sessionUpdate": "user_message_chunk", "content": { "type": "text", "text": sub.text } })]
        }
        _ => vec![],
    }
}

fn tool_args(u: &Value, title: &str) -> String {
    if !u["rawInput"].is_null() {
        return u["rawInput"].to_string();
    }
    let detail = title.split_once(char::is_whitespace).map_or("", |(_, rest)| rest.trim());
    if detail.is_empty() { "{}".to_string() } else { detail.to_string() }
}

fn extract_content(u: &Value) -> String {
    let Some(items) = u["content"].as_array() else { return String::new() };
    let parts: Vec<&str> = items.iter().filter_map(|item| item["content"]["text"].as_str()).collect();
    parts.join("\n")
}

fn infer_output_kind(name: &str, output: &str) -> OutputKind {
    if name == "edit" && output.lines().any(|l| l.starts_with("@@") || l.starts_with("--- ")) {
        OutputKind::Diff
    } else if name == "bash" {
        OutputKind::Tail
    } else {
        OutputKind::Plain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_deltas_and_epoch_resets_behave_cleanly() {
        let mut f = Feed::default();
        f.show_prompt("hi");
        // TurnStart arrives before Submitted; the echoing Submitted is still deduplicated.
        f.push_event(Event::TurnStart);
        let legacy = f.push_event(Event::submitted("hi"));
        assert_eq!(legacy.len(), 1);
        f.push_event(Event::Text { text: "hello".into() });
        let first = f.slice(None);
        assert!(first.full);
        assert_eq!(first.events.len(), 3, "Submitted + TurnStart + Text (no duplicate Submitted)");

        let empty = f.slice(Some(FeedCursor { epoch: first.epoch, seq: first.seq }));
        assert!(!empty.full && empty.events.is_empty());

        f.push_event(Event::Text { text: " world".into() });
        let delta = f.slice(Some(FeedCursor { epoch: first.epoch, seq: first.seq }));
        assert!(!delta.full);
        assert_eq!(delta.events.len(), 1);

        f.reset();
        f.push_update(&json!({ "sessionUpdate": "user_message_chunk", "content": { "text": "re" } }));
        f.push_update(&json!({ "sessionUpdate": "user_message_chunk", "content": { "text": "play" } }));
        let after_reset = f.slice(Some(FeedCursor { epoch: delta.epoch, seq: delta.seq }));
        assert!(after_reset.full);
        assert_eq!(after_reset.events.len(), 1);
        let ev: Event = serde_json::from_value(after_reset.events[0].clone()).unwrap();
        assert!(matches!(ev, Event::Submitted(s) if s.text == "replay"));
    }

    #[test]
    fn replay_tool_calls_keep_their_output_and_status() {
        let mut f = Feed::default();
        f.push_update(&json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "c1",
            "title": "bash ls -la",
            "status": "completed",
            "rawInput": { "command": "ls -la" },
            "content": [{ "type": "content", "content": { "type": "text", "text": "Cargo.toml" } }]
        }));
        let snap = f.slice(None);
        assert_eq!(snap.events.len(), 2);
        let ev0: Event = serde_json::from_value(snap.events[0].clone()).unwrap();
        let ev1: Event = serde_json::from_value(snap.events[1].clone()).unwrap();
        assert!(matches!(ev0, Event::ToolStart { name, .. } if name == "bash"));
        assert!(
            matches!(ev1, Event::ToolEnd { ok: true, output, kind: OutputKind::Tail, .. } if output == "Cargo.toml")
        );
    }
}
