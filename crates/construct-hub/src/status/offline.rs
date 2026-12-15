//! Offline status and the persisted hub view record (#529).

use super::{PeerStatus, Phase, Readiness, Route, Status};
use crate::files::{Files, Installation};
use crate::registry::Registry;
use anyhow::Result;
use construct_core::hub_state::{self, HubFacts, HubView, ReadinessPhase, RouteHealth};

impl Status {
    /// Status read from disk, for when no hub answers.
    pub fn offline(files: &Files) -> Result<Self> {
        Self::offline_with(files, None)
    }

    /// Status read from disk, with the control-socket error when the socket
    /// itself was unavailable (#529). `socket_error` is a short, secret-free
    /// reason (a path and an OS error).
    pub fn offline_with(files: &Files, socket_error: Option<String>) -> Result<Self> {
        let key = files.public_key()?;
        let registry = Registry::load(&files.registry())?;
        let readiness = Readiness::offline(files)?;
        let has_service = Installation::load(files)?.is_some();
        let record = load_record(files);
        let phase = readiness.as_ref().map(|r| match r.phase {
            Phase::Stopped => ReadinessPhase::Stopped,
            Phase::Starting => ReadinessPhase::Starting,
            Phase::Waiting => ReadinessPhase::Waiting,
            Phase::Listening => ReadinessPhase::Listening,
        });
        let route = readiness.as_ref().map(|r| route_health(r.route));
        let intended = readiness.as_ref().map(|r| r.requested.clone()).or_else(|| record.intended_listen.clone());
        let managed = readiness
            .as_ref()
            .map(|r| r.managed)
            .or_else(|| record.mode.map(|m| m == construct_core::hub_state::HubMode::Managed));
        let facts = HubFacts {
            reachable: false,
            socket_error,
            running: false,
            peer_count: registry.peers().len(),
            has_service,
            managed,
            phase,
            route,
            intended,
            bound: record.bound_listen.clone(),
            since: record.since,
            reason: readiness.as_ref().and_then(|r| r.reason.clone()),
            retry_at: record.retry_at,
            last_failure: readiness.as_ref().and_then(|r| r.last_failure.clone()).or(record.last_failure.clone()),
            previous_listen: readiness
                .as_ref()
                .and_then(|r| r.previous_listen.clone())
                .or(record.previous_listen.clone()),
            last_transition: record.last_transition.clone(),
        };
        let hub = hub_state::classify(&facts);
        Ok(Self {
            running: false,
            pid: None,
            listen: None,
            readiness,
            hub,
            key,
            socket: files.socket().display().to_string(),
            webhooks: None,
            pairing_until: None,
            peers: registry.peers().iter().cloned().map(PeerStatus::offline).collect(),
        })
    }

    /// The classified view, synthesizing one for an older hub that did not
    /// serialize the newer fields.
    #[must_use]
    pub fn view(&self) -> HubView {
        if self.hub != HubView::default() {
            return self.hub.clone();
        }
        let readiness = self.readiness.as_ref();
        let facts = HubFacts {
            reachable: self.running,
            socket_error: None,
            running: self.running,
            peer_count: self.peers.len(),
            has_service: readiness.is_some_and(|r| r.managed),
            managed: readiness.map(|r| r.managed).or(if self.running { Some(false) } else { None }),
            phase: readiness.map(|r| match r.phase {
                Phase::Stopped => ReadinessPhase::Stopped,
                Phase::Starting => ReadinessPhase::Starting,
                Phase::Waiting => ReadinessPhase::Waiting,
                Phase::Listening => ReadinessPhase::Listening,
            }),
            route: readiness.map(|r| route_health(r.route)),
            intended: readiness.map(|r| r.requested.clone()),
            bound: self.listen.clone(),
            since: readiness.and_then(|r| r.since),
            reason: readiness.and_then(|r| r.reason.clone()),
            retry_at: readiness.and_then(|r| r.retry_at),
            last_failure: readiness.and_then(|r| r.last_failure.clone()),
            previous_listen: readiness.and_then(|r| r.previous_listen.clone()),
            last_transition: None,
        };
        hub_state::classify(&facts)
    }
}

fn route_health(route: Route) -> RouteHealth {
    match route {
        Route::Unknown => RouteHealth::Unknown,
        Route::ProviderUnavailable => RouteHealth::ProviderUnavailable,
        Route::ProviderReady => RouteHealth::ProviderReady,
    }
}

fn record_path(files: &Files) -> std::path::PathBuf {
    files.home.join("hub/state.json")
}

fn load_record(files: &Files) -> HubView {
    std::fs::read(record_path(files))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<HubView>(&bytes).ok())
        .unwrap_or_default()
}

/// Persist the last useful hub view (no keys, no config secrets) so offline
/// status keeps the last transition, bound endpoint and failure context (#529).
pub(crate) fn save_record(files: &Files, view: &HubView) {
    match serde_json::to_vec_pretty(view) {
        Ok(mut bytes) => {
            bytes.push(b'\n');
            if let Err(e) = construct_core::home::write_atomic(&record_path(files), &bytes) {
                eprintln!("construct hub: cannot record state: {e:#}");
            }
        }
        Err(e) => eprintln!("construct hub: cannot encode state: {e:#}"),
    }
}
