//! One explicit state machine for the hub and peer views (#529).
//!
//! The hub reports facts, the CLI prints them and the TUI draws them; all
//! three classify those facts through the pure functions here so a stopped
//! hub, a retrying listener and a cached peer row read the same everywhere.
//! Trust (what the registry knows about a peer) and connectivity (whether a
//! live link exists right now) are separate values: a missing local hub never
//! turns a pinned peer into an offline or untrusted peer.

use serde::{Deserialize, Serialize};

mod peer;
mod text;
pub use peer::{AWAY_SECS, Connectivity, PeerDisplay, Trust, peer_display};
use text::address_mismatch;
pub use text::{hub_action, hub_reason, span};

/// What the hub itself is doing, from the operator's point of view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HubState {
    /// Nothing configured (or an idle installation): stay quiet.
    #[default]
    NoPeers,
    /// Configured peers exist and no hub is running.
    Stopped,
    /// The control socket could not be reached or read.
    Unavailable,
    /// A managed hub is up and binding its first listener.
    Starting,
    /// Waiting for a connection provider (Tailscale) to become ready.
    WaitingProvider,
    /// Waiting to bind (port busy, provider address changed, ...); retrying.
    Retrying,
    /// A peer listener is bound.
    Listening,
    /// Something needs a person: a missing/changed identity or a bad listener.
    Failed,
}

impl HubState {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::NoPeers => "no peers",
            Self::Stopped => "stopped",
            Self::Unavailable => "control socket unavailable",
            Self::Starting => "starting",
            Self::WaitingProvider => "waiting for connection provider",
            Self::Retrying => "retrying listener",
            Self::Listening => "listening",
            Self::Failed => "needs attention",
        }
    }

    /// The control socket answered (or should answer): peer actions can go
    /// through the hub even while its listener is still retrying.
    #[must_use]
    pub const fn control_reachable(self) -> bool {
        matches!(self, Self::Starting | Self::WaitingProvider | Self::Retrying | Self::Listening)
    }

    /// Cached rows come from files and must be marked; anything else is live.
    #[must_use]
    pub const fn is_cached(self) -> bool {
        !self.control_reachable()
    }

    /// Keep an unused installation quiet in the TUI.
    #[must_use]
    pub const fn is_quiet(self, peers: usize) -> bool {
        peers == 0 && matches!(self, Self::NoPeers | Self::Stopped)
    }
}

/// How the hub was (or is intended to be) started.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HubMode {
    /// A foreground `construct hub` process.
    Foreground,
    /// A per-user service job (`hub --managed`).
    Managed,
}

impl HubMode {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Foreground => "foreground",
            Self::Managed => "managed service",
        }
    }
}

/// Readiness of the external route to the listener, when it can be known.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteHealth {
    /// A direct socket (including a tunnel origin): external health is unknown.
    Unknown,
    ProviderUnavailable,
    ProviderReady,
}

impl RouteHealth {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Unknown => "route unknown (direct listener or tunnel origin)",
            Self::ProviderUnavailable => "provider unavailable",
            Self::ProviderReady => "provider ready",
        }
    }
}

/// What the operator can do next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HubAction {
    StartService,
    InstallService,
    StartForeground,
    Wait,
    ProvideConnection,
    FixIdentity,
    CheckSocket,
}

/// One recorded state change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transition {
    pub state: HubState,
    pub at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Plain facts from a status snapshot or from the files on disk.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HubFacts {
    /// The control socket answered with a status.
    pub reachable: bool,
    /// Why the socket could not be reached, when it failed rather than stopped.
    pub socket_error: Option<String>,
    pub running: bool,
    pub peer_count: usize,
    pub has_service: bool,
    pub managed: Option<bool>,
    /// The service readiness phase, if the hub is managed.
    pub phase: Option<ReadinessPhase>,
    pub route: Option<RouteHealth>,
    pub intended: Option<String>,
    pub bound: Option<String>,
    pub since: Option<u64>,
    pub reason: Option<String>,
    pub retry_at: Option<u64>,
    pub last_failure: Option<String>,
    pub previous_listen: Option<String>,
    pub last_transition: Option<Transition>,
}

/// The readiness phase as reported by a hub's `readiness` object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadinessPhase {
    Stopped,
    Starting,
    Waiting,
    Listening,
}

/// The classified hub view shared by the CLI and the TUI.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubView {
    pub state: HubState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<HubMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intended_listen: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bound_listen: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<RouteHealth>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_failure: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_listen: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_transition: Option<Transition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<HubAction>,
    /// A known listener address mismatch (for example a changed service URL).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address_warning: Option<String>,
}

/// Classify the hub facts into the one explicit state machine.
#[must_use]
pub fn classify(facts: &HubFacts) -> HubView {
    let mut view = HubView {
        state: HubState::NoPeers,
        mode: match (facts.managed, facts.running) {
            (Some(true), _) => Some(HubMode::Managed),
            (Some(false), _) => Some(HubMode::Foreground),
            (None, true) => Some(HubMode::Foreground),
            (None, false) if facts.has_service => Some(HubMode::Managed),
            (None, false) => None,
        },
        intended_listen: facts.intended.clone(),
        bound_listen: facts.bound.clone(),
        route: facts.route,
        since: facts.since,
        reason: facts.reason.clone(),
        retry_at: facts.retry_at,
        last_failure: facts.last_failure.clone(),
        previous_listen: facts.previous_listen.clone(),
        last_transition: facts.last_transition.clone(),
        action: None,
        address_warning: None,
    };
    if let Some(err) = &facts.socket_error {
        view.state = HubState::Unavailable;
        view.reason = Some(err.clone());
        view.action = Some(HubAction::CheckSocket);
        return view;
    }
    if facts.reachable && facts.running {
        match facts.phase {
            Some(ReadinessPhase::Starting) => {
                view.state = HubState::Starting;
                view.action = Some(HubAction::Wait);
            }
            Some(ReadinessPhase::Waiting) if facts.route == Some(RouteHealth::ProviderUnavailable) => {
                view.state = HubState::WaitingProvider;
                view.action = Some(HubAction::ProvideConnection);
            }
            Some(ReadinessPhase::Waiting) => {
                view.state = HubState::Retrying;
                view.action = Some(HubAction::Wait);
            }
            Some(ReadinessPhase::Stopped) => {
                view.state = HubState::Failed;
                view.action = Some(HubAction::FixIdentity);
            }
            Some(ReadinessPhase::Listening) | None if facts.bound.is_some() => {
                view.state = HubState::Listening;
            }
            Some(ReadinessPhase::Listening) | None if facts.managed == Some(false) => {
                view.state = HubState::Failed;
                view.reason = Some("no peer listener is bound".into());
                view.action = Some(HubAction::CheckSocket);
            }
            Some(ReadinessPhase::Listening) | None => {
                view.state = HubState::Starting;
                view.action = Some(HubAction::Wait);
            }
        }
    } else if facts.managed == Some(true) || facts.has_service {
        if facts.reason.is_some() {
            view.state = HubState::Failed;
            view.action = Some(HubAction::FixIdentity);
        } else if facts.peer_count == 0 {
            view.state = HubState::NoPeers;
        } else {
            view.state = HubState::Stopped;
            view.action = Some(HubAction::StartService);
        }
    } else if facts.peer_count == 0 {
        view.state = HubState::NoPeers;
        view.action = Some(HubAction::InstallService);
    } else {
        view.state = HubState::Stopped;
        view.action = Some(if facts.has_service { HubAction::StartService } else { HubAction::StartForeground });
    }
    if let Some(bound) = &view.bound_listen {
        if let Some(previous) = &view.previous_listen
            && previous != bound
        {
            view.address_warning = Some(format!(
                "listener address changed from {previous} to {bound}; update peers that still dial the old address"
            ));
        } else if let Some(intended) = &view.intended_listen
            && let Some(warning) = address_mismatch(intended, bound)
        {
            view.address_warning = Some(warning);
        }
    }
    view
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> HubFacts {
        HubFacts { reachable: true, running: true, peer_count: 1, ..HubFacts::default() }
    }

    #[test]
    fn hub_transitions_are_distinct_and_quiet_when_unused() {
        let mut f = facts();
        f.running = false;
        f.reachable = false;
        f.peer_count = 0;
        assert_eq!(classify(&f).state, HubState::NoPeers, "unused foreground install stays quiet");
        f.peer_count = 1;
        let v = classify(&f);
        assert_eq!(v.state, HubState::Stopped);
        assert_eq!(v.action, Some(HubAction::StartForeground));

        f.has_service = true;
        f.managed = Some(true);
        assert_eq!(classify(&f).action, Some(HubAction::StartService));
        f.reason = Some("missing hub.key".into());
        assert_eq!(classify(&f).state, HubState::Failed);

        f.reason = None;
        f.socket_error = Some("permission denied".into());
        assert_eq!(classify(&f).state, HubState::Unavailable);

        let mut ready = facts();
        ready.managed = Some(true);
        ready.has_service = true;
        ready.phase = Some(ReadinessPhase::Starting);
        assert_eq!(classify(&ready).state, HubState::Starting);
        ready.phase = Some(ReadinessPhase::Waiting);
        ready.route = Some(RouteHealth::ProviderUnavailable);
        ready.reason = Some("NeedsLogin".into());
        assert_eq!(classify(&ready).state, HubState::WaitingProvider);
        ready.route = Some(RouteHealth::Unknown);
        ready.reason = Some("cannot bind".into());
        assert_eq!(classify(&ready).state, HubState::Retrying);
        ready.phase = Some(ReadinessPhase::Listening);
        ready.route = Some(RouteHealth::Unknown);
        ready.bound = Some("ws://127.0.0.1:9443".into());
        assert_eq!(classify(&ready).state, HubState::Listening);
    }

    #[test]
    fn a_listener_mismatch_is_explained_once_and_never_suggests_repair() {
        let mut f = facts();
        f.managed = Some(true);
        f.phase = Some(ReadinessPhase::Listening);
        f.intended = Some("127.0.0.1:9443".into());
        f.bound = Some("ws://127.0.0.1:9444".into());
        let v = classify(&f);
        let warn = v.address_warning.unwrap();
        assert!(warn.contains("9444") && warn.contains("9443"), "{warn}");
        assert!(!warn.to_lowercase().contains("re-pair"), "{warn}");
        f.intended = Some("tailscale:9443".into());
        f.bound = Some("ws://100.64.0.2:9443".into());
        assert!(classify(&f).address_warning.is_none(), "symbolic selector is not a mismatch");
    }

    #[test]
    fn peer_trust_and_connectivity_stay_separate() {
        let at = 10_000;
        assert_eq!(
            peer_display(Trust::Pinned, Connectivity::Unknown, false, true, Some(at - 60), None, at),
            PeerDisplay::Cached,
            "missing local hub marks cached, never down"
        );
        assert_eq!(
            peer_display(Trust::Pinned, Connectivity::Disconnected, false, false, Some(at - 60), Some(at - 10), at),
            PeerDisplay::Away
        );
        assert_eq!(
            peer_display(Trust::Pinned, Connectivity::Disconnected, false, false, None, None, at),
            PeerDisplay::Unknown
        );
        assert_eq!(
            peer_display(Trust::Pinned, Connectivity::Connected, true, false, Some(at - 60), None, at),
            PeerDisplay::Working
        );
        assert_eq!(
            peer_display(Trust::Revoked, Connectivity::Unknown, false, true, None, None, at),
            PeerDisplay::Revoked
        );
    }
}
