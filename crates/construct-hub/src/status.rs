//! What `construct hub status` reports, running or not (#360).
//!
//! A running hub answers over its control socket with live connection state;
//! with no hub, the same shape is read from the files (`running: false`,
//! every peer offline), so the command always works, with or without a TUI.

use crate::budget::BudgetView;
use crate::proxy::LlmUsage;
use crate::registry::{Peer, Registry};
use crate::view::{Activity, Lane, Question};
use construct_core::config::Llm;
use construct_core::hub_state::Connectivity;
pub use construct_core::hub_state::HubView;
use construct_core::permission::SudoAsk;
use serde::{Deserialize, Serialize};

mod offline;
mod readiness;
mod render;
pub(crate) use offline::save_record;
pub use readiness::{Phase, Readiness, Route};

/// The hub and its peers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// The running hub's construct version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The URL peers dial (`ws://host:port`), when running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listen: Option<String>,
    /// Absent on older hubs and homes without a service.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readiness: Option<Readiness>,
    /// The classified hub view (#529): emitted beside the older facts, so an
    /// older reader ignores it and a new one reads the same state everywhere.
    #[serde(flatten)]
    pub hub: HubView,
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

/// A pending peer-side `sudo` authentication prompt (#519). The secret
/// itself is never part of this value, status, or the session view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerSudo {
    /// The peer's request id, echoed only to the peer it came from.
    pub request: u64,
    /// What the peer's host broker is asking about; no secret fields.
    pub ask: SudoAsk,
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
    /// Live link state, kept separate from the registry's trust state (#529).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connectivity: Option<Connectivity>,
    /// Last confirmed authenticated activity (unix seconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_confirmed: Option<u64>,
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
    /// A peer-side `sudo` prompt waiting for a password (#519); metadata only,
    /// never the entered secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sudo: Option<PeerSudo>,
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
        let last_confirmed = Registry::last_confirmed(&peer);
        Self {
            peer,
            online: false,
            remote: None,
            connectivity: Some(Connectivity::Unknown),
            last_confirmed,
            code: None,
            llm: None,
            llm_mode: None,
            asked_model: None,
            expires: None,
            working: false,
            questions: vec![],
            sudo: None,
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
    use construct_core::hub_state::{self, HubState, RouteHealth};

    fn running_status() -> Status {
        let peer = Peer { key: Some("ab".repeat(32)), last_activity: Some(100), ..Peer::new("old-pc", State::Pending) };
        Status {
            running: true,
            pid: Some(42),
            version: Some("0.9.5".into()),
            readiness: None,
            listen: Some("ws://127.0.0.1:9443".into()),
            hub: HubView {
                state: HubState::Listening,
                mode: Some(hub_state::HubMode::Foreground),
                bound_listen: Some("ws://127.0.0.1:9443".into()),
                route: Some(RouteHealth::Unknown),
                ..HubView::default()
            },
            key: Some("cd".repeat(32)),
            socket: "/h/hub.sock".into(),
            webhooks: None,
            pairing_until: Some(400),
            peers: vec![PeerStatus {
                online: true,
                connectivity: Some(Connectivity::Connected),
                code: Some("K7M-4QP".into()),
                ..PeerStatus::offline(peer)
            }],
        }
    }

    #[test]
    fn renders_running_and_offline_rows() {
        let s = running_status();
        let text = s.render(220);
        assert!(text.contains("hub: running (pid 42), peers dial ws://127.0.0.1:9443"), "{text}");
        assert!(text.contains("old-pc  pending  online  last confirmed 2m ago, disconnect unknown  key abababababababab…  code K7M-4QP"), "{text}");
        assert!(text.contains("pairing: open for 3m"), "{text}");
        assert!(text.contains("route: route unknown (direct listener or tunnel origin)"), "{text}");
        let mut over = PeerStatus::offline(Peer { model: Some("small".into()), ..Peer::new("pi", State::Pinned) });
        over.asked_model = Some("big".into());
        let asked =
            PeerStatus { asked_model: Some("big".into()), ..PeerStatus::offline(Peer::new("pc", State::Pinned)) };
        let text = Status { peers: vec![over, asked], ..s.clone() }.render(220);
        assert!(
            text.contains(
                "pi  pinned  unknown  last confirmed unknown, disconnect unknown  model small (set at the hub)"
            ),
            "{text}"
        );
        assert!(
            text.contains("pc  pinned  unknown  last confirmed unknown, disconnect unknown  model big\n"),
            "{text}"
        );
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
        assert!(
            text.contains(
                "box  pinned  unknown  last confirmed unknown, disconnect unknown  2 wake lanes, 1 need attention\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("    w1  turn 1 idle (error)  ! ended in error  `construct hub session box --session w1`"),
            "{text}"
        );
        assert!(!text.contains("w2"), "a quiet lane stays out of status: {text}");
        let none = Status {
            running: false,
            pid: None,
            version: None,
            listen: None,
            hub: HubView { state: HubState::NoPeers, ..HubView::default() },
            key: None,
            peers: vec![],
            ..s.clone()
        };
        assert!(none.render(0).contains("hub: not running") && none.render(0).contains("peers: none"));
        assert!(s.render(220).contains("version: 0.9.5"), "{}", s.render(220));
        assert!(!none.render(0).contains("version:"), "{}", none.render(0));
        // Backward compatibility: missing `version` deserializes as None and
        // a None version is omitted from JSON.
        let mut json = serde_json::to_value(&s).unwrap();
        json.as_object_mut().unwrap().remove("version");
        assert_eq!(serde_json::from_value::<Status>(json).unwrap().version, None);
        let json = serde_json::to_value(&none).unwrap();
        assert!(json.get("version").is_none(), "{json}");
    }
}
