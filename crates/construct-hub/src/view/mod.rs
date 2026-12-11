//! What `construct hub session <peer>` shows (#362): the peer's session as
//! the hub holds it, with the transcript rendered from its `session/update`s,
//! the permission questions waiting for a human, and optional incremental event
//! deltas for the TUI.
//!
//! The design choice: the hub keeps the peer's raw updates and renders them
//! only when asked, so a reattach that replays the session (ADR 0033) simply
//! replaces what is kept and the rendering never has to merge two views.

mod render;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::VecDeque;

pub use render::lanes;
pub(crate) use render::{reply, transcript};

/// One peer's session, for the control socket and the CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionView {
    pub peer: String,
    /// Whether an ACP attachment is live on the peer's link.
    pub attached: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The working directory the peer reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// The last turn report: `{sessionId, turn, state, stopReason?}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<Value>,
    /// The prompt in flight, until its answer arrives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// The idempotency key of the prompt in flight, so a client that sent
    /// it can tell its own completion from a later prompt's (#366).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// How the last answered prompt ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
    /// The last answered prompt: its key, how it ended and what the peer's
    /// agent said in reply (#366).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered: Option<Answered>,
    /// Why the session could not be opened, if it could not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub transcript: String,
    pub questions: Vec<Question>,
    /// This view is one of the peer's wake lanes, not its interactive
    /// session (#418).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wake: bool,
    /// The peer's wake lanes, on the interactive session's view (#418).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lanes: Vec<Lane>,
    /// Structured events for a TUI client that requested incremental deltas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feed: Option<EventFeed>,
    /// Peer's construct version from its ACP `initialize` response.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Live progress of the running turn (start time, last event, active step).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<Activity>,
}

/// Live progress of an active turn on a peer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    /// Unix seconds when the active turn started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<u64>,
    /// Unix seconds when the latest event arrived from the peer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_at: Option<u64>,
    /// Short label for what the peer is currently doing (`bash du -sh`, `writing`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Cursor a TUI passes to `Request::Session` for incremental event deltas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedCursor {
    pub epoch: u64,
    pub seq: u64,
}

/// Incremental or full batch of serialized `construct_core::event::Event`s.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventFeed {
    pub epoch: u64,
    pub seq: u64,
    pub full: bool,
    pub events: Vec<Value>,
}

/// One session a peer started on its own (a wake, #418), as the hub saw it
/// through the peer's turn reports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lane {
    pub session: String,
    /// `working`, `waiting` or `idle`.
    pub state: String,
    pub turn: u64,
    /// How its last turn ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<String>,
    /// Why a human should look: `permission` (a question waits) or `error`
    /// (its last turn failed and nobody has opened the lane since).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attention: Option<String>,
    /// Open permission questions.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub questions: usize,
}

const fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// A prompt the peer has answered, as the `peer` tool reports it (#366).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answered {
    /// The idempotency key it was sent with.
    pub key: String,
    /// `end_turn`, `cancelled`, `error: …`.
    pub stop: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<u64>,
    /// The agent's words after the prompt, tool lines left out.
    pub reply: String,
    /// Who cancelled the turn when `stop == "cancelled"` (`"user"` or `"tool"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancelled_by: Option<String>,
}

/// A permission question from the peer, waiting for `construct hub answer`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub title: String,
    /// The option ids the peer offers (`once`, `session`, `deny`, …).
    pub options: Vec<String>,
    /// The peer's wording for each option, in the same order (#365).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
    /// The session asking, on the peer-wide list (`construct hub status`),
    /// where a wake lane's questions follow the interactive session's (#418).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

/// The option ids a `session/request_permission` offers.
pub(crate) fn options(params: &Value) -> Vec<String> {
    params["options"]
        .as_array()
        .map(|o| o.iter().filter_map(|o| o["optionId"].as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

pub(crate) fn question(params: &Value) -> Question {
    let labels = params["options"]
        .as_array()
        .map(|o| o.iter().map(|o| o["name"].as_str().unwrap_or_default().to_string()).collect())
        .unwrap_or_default();
    Question {
        title: params["toolCall"]["title"].as_str().unwrap_or("permission").to_string(),
        options: options(params),
        labels,
        session: None,
    }
}

/// Keep one transcript update; the oldest drops past `cap`.
pub(crate) fn keep(updates: &mut VecDeque<Value>, update: Value, cap: usize) {
    if updates.len() == cap {
        updates.pop_front();
    }
    updates.push_back(update);
}

/// Show a prompt the hub sent: ACP agents do not echo a live prompt back,
/// only a `session/load` replays it, so a resend after one may find it
/// already shown as the latest user message.
pub(crate) fn show_prompt(updates: &mut VecDeque<Value>, text: &str, cap: usize) {
    let (mut last, mut open) = (String::new(), false);
    for u in updates.iter() {
        if u["sessionUpdate"] == "user_message_chunk" {
            if !open {
                last.clear();
            }
            last.push_str(u["content"]["text"].as_str().unwrap_or_default());
        }
        open = u["sessionUpdate"] == "user_message_chunk";
    }
    if last != text {
        let said = json!({ "sessionUpdate": "user_message_chunk", "content": { "type": "text", "text": text } });
        keep(updates, said, cap);
    }
}
