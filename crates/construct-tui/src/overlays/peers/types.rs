//! Wire types and the [`PeerHub`] trait shared across the peer tile, popup,
//! attach view and poller. Pure data and sanitizers with no UI state.

use construct_core::config::Llm;
use construct_core::event::Event;
use construct_core::hub_state::{Connectivity, HubView};
use construct_core::journal::Totals;
use construct_core::permission::{SecretReply, SudoPrompt};
use std::time::{SystemTime, UNIX_EPOCH};

/// Snapshot of the currently focused peer session for the composer, activity
/// line and status bar.
pub(crate) struct Focused<'a> {
    pub(crate) id: &'a str,
    pub(crate) lane: Option<&'a str>,
    pub(crate) working: bool,
    pub(crate) started_at: Option<u64>,
    pub(crate) last_at: Option<u64>,
    pub(crate) activity: Option<&'a str>,
    pub(crate) model: Option<&'a str>,
    pub(crate) model_set: bool,
    pub(crate) session: Option<&'a str>,
    pub(crate) scroll: usize,
    pub(crate) totals: &'a Totals,
}

/// Resolved target when opening the model picker for the focused peer (#514).
pub(crate) struct ModelTarget {
    pub(crate) id: String,
    pub(crate) current: Option<String>,
    pub(crate) override_set: bool,
}

/// What `attach_key` wants the app to do (besides consuming or ignoring).
pub(crate) enum AttachAction {
    Ignored,
    Consumed,
    Toast(ratatui::style::Color, String),
}

/// How the user closed the peer popup, so `motion` can tint its ghost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Decision {
    Allow { pop: bool },
    Always { pop: bool },
    Deny { pop: bool },
    Later,
}

/// Where a peer stands in the hub's registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// A slot an invite or `construct build` made; nobody has joined it yet.
    Expected,
    /// A join waiting for a human, with its link open.
    Pending,
    Pinned,
    Revoked,
}

/// A permission question a peer is waiting on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub title: String,
    /// `(option id, the peer's wording)`, in the order offered.
    pub options: Vec<(String, String)>,
}

/// A session a peer started on its own (a wake lane, #418).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lane {
    pub session: String,
    /// `working`, `waiting` or `idle`.
    pub state: String,
    pub turn: u64,
    /// How its last turn ended.
    pub stop: Option<String>,
    /// Why a human should look: `permission` or `error`.
    pub attention: Option<String>,
}

/// One peer as the hub reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerRow {
    pub id: String,
    pub standing: Standing,
    pub online: bool,
    /// A prompt is in flight or the peer's turn is running.
    pub working: bool,
    /// Unix seconds of the last message or disconnect.
    pub last_seen: Option<u64>,
    /// Live link state, separate from the registry's trust standing.
    pub connectivity: Connectivity,
    /// Unix seconds of the last confirmed authenticated activity.
    pub last_confirmed: Option<u64>,
    /// Unix seconds when the hub observed the link end; absent after an
    /// abrupt hub exit.
    pub disconnected_at: Option<u64>,
    /// These rows came from disk while no control socket answered.
    pub cached: bool,
    /// The address the live link came from.
    pub remote: Option<String>,
    /// The SAS code of a waiting join; the peer prints the same.
    pub code: Option<String>,
    /// Unix seconds when a waiting join is turned away.
    pub expires: Option<u64>,
    pub questions: Vec<Question>,
    /// A pending peer-side `sudo` password prompt (#519).
    pub sudo: Option<Box<SudoPrompt>>,
    /// The model its calls use, and whether the hub set it (#390).
    pub model: Option<(String, bool)>,
    /// Where the peer's model calls go (`local` or `hub`), reported on connect (#514).
    pub llm_mode: Option<Llm>,
    /// The peer's construct version, from ACP `initialize`.
    pub version: Option<String>,
    /// Its wake lanes, most recent first (#418).
    pub lanes: Vec<Lane>,
}

impl PeerRow {
    /// Lanes waiting for a human.
    pub(super) fn attention(&self) -> usize {
        self.lanes.iter().filter(|l| l.attention.is_some()).count()
    }
}

/// What a human did about a peer (or the hub itself).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// Explicitly start the installed hub service (#529).
    StartHub,
    Approve(String),
    Deny(String),
    Prompt {
        id: String,
        session: Option<String>,
        text: String,
    },
    /// Cancel the running turn on `id` (or on its wake lane `session`).
    Cancel {
        id: String,
        session: Option<String>,
    },
    /// Start a fresh session on `id`, closing the one it runs now (#540).
    New {
        id: String,
    },
    /// Use `model` for a peer's model calls; `None` clears the override.
    Model {
        id: String,
        model: Option<String>,
    },
    /// Answer question `question` (1-based) with `option`; `title` is the
    /// question the human saw, so a list that moved under them is refused.
    Answer {
        id: String,
        question: usize,
        title: String,
        option: String,
    },
}

/// Structured snapshot or incremental event delta for one peer session.
#[derive(Debug, Clone)]
pub struct PeerSession {
    pub attached: bool,
    pub session: Option<String>,
    pub cwd: Option<String>,
    pub state: Option<String>,
    pub turn: Option<u64>,
    pub stop: Option<String>,
    pub prompt: Option<String>,
    pub error: Option<String>,
    pub wake: bool,
    pub version: Option<String>,
    pub started_at: Option<u64>,
    pub last_at: Option<u64>,
    pub activity: Option<String>,
    pub epoch: u64,
    pub seq: u64,
    pub full: bool,
    pub events: Vec<Event>,
}

/// One secret answer sent from the popup to the poller (never logged as a
/// notice; `SecretInput` redacts its `Debug`).
pub(super) struct SecretAct {
    pub(super) id: String,
    pub(super) request: u64,
    pub(super) input: SecretReply,
}

/// The hub, as the TUI reaches it. The binary implements it over the hub's
/// control socket when it is built with the `hub` feature.
#[async_trait::async_trait]
pub trait PeerHub: Send + Sync {
    /// The classified hub state and every known peer; offline rows are
    /// cached, never dropped when the hub goes away.
    async fn snapshot(&self) -> (HubView, Vec<PeerRow>);
    async fn act(&self, act: Act) -> Result<(), String>;
    /// Submit one answer to a peer's pending `sudo` prompt (#519). The secret
    /// is delivered once and never echoed in errors or notices.
    async fn secret(&self, id: &str, request: u64, input: SecretReply) -> Result<(), String>;
    /// One peer's session (interactive or wake lane `lane`) with structured
    /// events after `cursor` (`Some((epoch, seq))`), or full snapshot when `None`.
    async fn session(&self, id: &str, lane: Option<&str>, cursor: Option<(u64, u64)>) -> Result<PeerSession, String>;
}

/// The peer the attach view shows, and its lane (`None`: interactive).
pub(crate) type Watched = Option<(String, Option<String>)>;

/// What the poller tells the UI.
pub(crate) enum Msg {
    Hub(HubView, Vec<PeerRow>),
    /// An act finished: what to say about it, or why it failed.
    /// `show_focused` mirrors the notice into the focused peer view.
    Done {
        show_focused: bool,
        res: Result<String, String>,
    },
    /// `(peer, lane)` and its session's structured snapshot/delta.
    Session(String, Option<String>, Box<Result<PeerSession, String>>),
}

/// Peer text cannot emit terminal commands or hide content with carriage returns.
pub(super) fn clean(text: &str) -> String {
    text.chars()
        .flat_map(|c| if c.is_control() && c != '\n' { c.escape_default().collect() } else { vec![c] })
        .collect()
}

/// Unix seconds now.
pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[cfg(test)]
pub(super) fn test_row(id: &str, standing: Standing) -> PeerRow {
    PeerRow {
        id: id.into(),
        standing,
        online: true,
        working: false,
        last_seen: None,
        connectivity: Connectivity::Connected,
        last_confirmed: None,
        disconnected_at: None,
        cached: false,
        remote: Some("10.0.0.5:5000".into()),
        code: None,
        expires: None,
        questions: vec![],
        sudo: None,
        model: None,
        llm_mode: None,
        version: None,
        lanes: vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peer_text_cannot_carry_escapes() {
        assert_eq!(clean("a\x1b[2Jb\rc\nd"), "a\\u{1b}[2Jb\\rc\nd");
    }
}
