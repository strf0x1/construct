//! What `construct hub status` reports, running or not (#360).
//!
//! A running hub answers over its control socket with live connection state;
//! with no hub, the same shape is read from the files (`running: false`,
//! every peer offline), so the command always works, with or without a TUI.

use crate::budget::BudgetView;
use crate::files::Files;
use crate::proxy::LlmUsage;
use crate::registry::{Peer, Registry};
use crate::view::{self, Activity, Lane, Question};
use anyhow::Result;
use construct_core::config::Llm;
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

mod readiness;
pub use readiness::{Phase, Readiness, Route};

/// The hub and its peers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// The URL peers dial (`ws://host:port`), when running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen: Option<String>,
    /// Absent on older hubs and homes without a service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readiness: Option<Readiness>,
    /// The controller's public key (hex), once one exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub socket: String,
    /// Where webhooks are accepted (`http://host:port/hooks/`), when any are (#420).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhooks: Option<String>,
    /// Unix seconds until which unknown ids may wait for approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pairing_until: Option<u64>,
    pub peers: Vec<PeerStatus>,
}

/// One registry row plus its live connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PeerStatus {
    #[serde(flatten)]
    pub peer: Peer,
    pub online: bool,
    /// The address the live link came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    /// The SAS code of a join waiting for approval; the peer shows the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// What the peer's hub-proxied model calls used since the hub started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm: Option<LlmUsage>,
    /// Where this peer's model calls go (`local` or `hub`), reported on connect (#514).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm_mode: Option<Llm>,
    /// The model selector the peer last sent through the hub (#390). The
    /// row's own `model` is the hub's override, which wins over it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_model: Option<String>,
    /// Unix seconds when a waiting join is turned away (#365).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<u64>,
    /// A prompt is in flight or the peer reports its turn running (#365).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub working: bool,
    /// The peer's open permission questions, for the TUI's panel (#365):
    /// its interactive session's, then each wake lane's (#418).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<Question>,
    /// Sessions the peer started on its own, most recent first (#418).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lanes: Vec<Lane>,
    /// Its model budget and what it used of it, when one is set (#418).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<BudgetView>,
    /// Webhooks held for it while it is offline (#420).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub held: usize,
    /// Peer's construct version from ACP `initialize`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Live progress of the peer's active turn, when working.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<Activity>,
}

const fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl PeerStatus {
    /// A row with no live link.
    #[must_use]
    pub fn offline(peer: Peer) -> Self {
        Self {
            peer,
            online: false,
            remote: None,
            code: None,
            llm: None,
            llm_mode: None,
            asked_model: None,
            expires: None,
            working: false,
            questions: vec![],
            lanes: vec![],
            budget: None,
            held: 0,
            version: None,
            activity: None,
        }
    }
}

impl PeerStatus {
    /// The model this peer's calls use, and whether the hub set it (#390):
    /// the override, else what the peer last asked for, if it called yet.
    #[must_use]
    pub fn model(&self) -> Option<(&str, bool)> {
        match (&self.peer.model, &self.asked_model) {
            (Some(m), _) => Some((m, true)),
            (None, Some(m)) => Some((m, false)),
            (None, None) => None,
        }
    }
}

impl Status {
    /// Status read from disk, for when no hub answers.
    pub fn offline(files: &Files) -> Result<Self> {
        let key = files.public_key()?;
        let registry = Registry::load(&files.registry())?;
        Ok(Self {
            running: false,
            pid: None,
            listen: None,
            readiness: Readiness::offline(files)?,
            key,
            socket: files.socket().display().to_string(),
            webhooks: None,
            pairing_until: None,
            peers: registry.peers().iter().cloned().map(PeerStatus::offline).collect(),
        })
    }

    /// Human-readable lines; `now` is unix seconds, for "seen 3m ago".
    #[must_use]
    pub fn render(&self, now: u64) -> String {
        let mut out = String::new();
        match (&self.listen, self.pid) {
            (Some(url), Some(pid)) if self.running => {
                let _ = writeln!(out, "hub: running (pid {pid}), peers dial {url}");
            }
            (None, Some(pid)) if self.running => {
                let _ = writeln!(out, "hub: running (pid {pid}), no peer listener");
            }
            _ => {
                let _ = writeln!(out, "hub: not running");
            }
        }
        if let Some(r) = &self.readiness {
            r.render(&mut out, now);
        }
        let missing = if self.readiness.as_ref().is_some_and(|r| r.managed) {
            "missing (restore hub.key from backup)"
        } else {
            "none yet (`construct hub key` creates it)"
        };
        let _ = writeln!(out, "key: {}", self.key.as_deref().unwrap_or(missing));
        let _ = writeln!(out, "socket: {}", self.socket);
        if let Some(url) = self.webhooks.as_deref().filter(|_| self.running) {
            let _ = writeln!(out, "webhooks: {url}<route>");
        }
        if let Some(until) = self.pairing_until.filter(|&u| u > now) {
            let _ = writeln!(out, "pairing: open for {}", left(until - now));
        }
        if self.peers.is_empty() {
            let _ = writeln!(out, "peers: none");
            return out;
        }
        let _ = writeln!(out, "peers:");
        for p in &self.peers {
            let link = if p.online { "online" } else { "offline" };
            let seen = p.peer.last_seen.map_or_else(|| "never seen".into(), |t| format!("seen {}", ago(now, t)));
            let key =
                p.peer.key.as_deref().and_then(|k| k.get(..16)).map(|k| format!("  key {k}…")).unwrap_or_default();
            let code = p.code.as_deref().map(|c| format!("  code {c}")).unwrap_or_default();
            let llm = p
                .llm
                .as_ref()
                .map(|u| {
                    format!("  llm {} calls, {} in / {} out tokens", u.requests, u.prompt_tokens, u.completion_tokens)
                })
                .unwrap_or_default();
            let model =
                p.model().map(|(m, over)| format!("  model {m}{}", if over { " (set at the hub)" } else { "" }));
            let model = model.unwrap_or_default();
            let lanes = match p.lanes.iter().filter(|l| l.attention.is_some()).count() {
                _ if p.lanes.is_empty() => String::new(),
                0 => format!("  {} wake lanes", p.lanes.len()),
                n => format!("  {} wake lanes, {n} need attention", p.lanes.len()),
            };
            let budget = p.budget.as_ref().map(|b| format!("  {}", b.render())).unwrap_or_default();
            let held = if p.held > 0 { format!("  {} webhook(s) held", p.held) } else { String::new() };
            let ver = p.version.as_deref().map(|v| format!("  v{v}")).unwrap_or_default();
            let work = p
                .activity
                .as_ref()
                .filter(|_| p.working)
                .map(|a| {
                    let dur = a.started_at.map(|s| format!(" {}", left(now.saturating_sub(s)))).unwrap_or_default();
                    let step = a.detail.as_deref().map(|d| format!(" ({d})")).unwrap_or_default();
                    format!("  working{dur}{step}")
                })
                .unwrap_or_default();
            let _ = writeln!(
                out,
                "  {}  {}  {link}  {seen}{ver}{key}{code}{work}{model}{llm}{budget}{held}{lanes}",
                p.peer.id,
                p.peer.state.label()
            );
            let loud: Vec<Lane> = p.lanes.iter().filter(|l| l.attention.is_some()).cloned().collect();
            out.push_str(&view::lanes(&p.peer.id, &loud, "    "));
        }
        out
    }
}

fn ago(now: u64, then: u64) -> String {
    format!("{} ago", left(now.saturating_sub(then)))
}

/// A span of seconds, coarsely: `40s`, `3m`, `2h`, `1d`.
#[must_use]
pub fn left(s: u64) -> String {
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::State;

    #[test]
    fn renders_running_and_offline_rows() {
        let peer = Peer { key: Some("ab".repeat(32)), last_seen: Some(100), ..Peer::new("old-pc", State::Pending) };
        let s = Status {
            running: true,
            pid: Some(42),
            readiness: None,
            listen: Some("ws://127.0.0.1:9443".into()),
            key: Some("cd".repeat(32)),
            socket: "/h/hub.sock".into(),
            webhooks: None,
            pairing_until: Some(400),
            peers: vec![PeerStatus { online: true, code: Some("K7M-4QP".into()), ..PeerStatus::offline(peer) }],
        };
        let text = s.render(220);
        assert!(text.contains("hub: running (pid 42), peers dial ws://127.0.0.1:9443"), "{text}");
        assert!(text.contains("old-pc  pending  online  seen 2m ago  key abababababababab…  code K7M-4QP"), "{text}");
        assert!(text.contains("pairing: open for 3m"), "{text}");
        let mut over = PeerStatus::offline(Peer { model: Some("small".into()), ..Peer::new("pi", State::Pinned) });
        over.asked_model = Some("big".into());
        let asked =
            PeerStatus { asked_model: Some("big".into()), ..PeerStatus::offline(Peer::new("pc", State::Pinned)) };
        let text = Status { peers: vec![over, asked], ..s.clone() }.render(220);
        assert!(text.contains("pi  pinned  offline  never seen  model small (set at the hub)"), "{text}");
        assert!(text.contains("pc  pinned  offline  never seen  model big\n"), "{text}");
        let lane = |sid: &str, attention: Option<&str>| Lane {
            session: sid.into(),
            state: "idle".into(),
            turn: 1,
            stop: Some("error".into()),
            attention: attention.map(str::to_string),
            questions: 0,
        };
        let busy = PeerStatus {
            lanes: vec![lane("w1", Some("error")), lane("w2", None)],
            ..PeerStatus::offline(Peer::new("box", State::Pinned))
        };
        let text = Status { peers: vec![busy], ..s.clone() }.render(220);
        assert!(text.contains("box  pinned  offline  never seen  2 wake lanes, 1 need attention\n"), "{text}");
        assert!(
            text.contains("    w1  turn 1 idle (error)  ! ended in error  `construct hub session box --session w1`"),
            "{text}"
        );
        assert!(!text.contains("w2"), "a quiet lane stays out of status: {text}");
        let none = Status { running: false, pid: None, listen: None, key: None, peers: vec![], ..s };
        assert!(none.render(0).contains("hub: not running") && none.render(0).contains("peers: none"));
    }
}
