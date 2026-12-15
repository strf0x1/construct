//! Classifying the running hub's live facts into the shared view (#529).

use super::Shared;
use crate::status::save_record;
use construct_core::hub_state::{HubFacts, HubView, ReadinessPhase, RouteHealth, Transition, classify};

impl Shared {
    /// The current classified view from live facts, keeping the recorded
    /// transition when the state did not change.
    pub(crate) fn current_view(&self, now: u64) -> HubView {
        let phase = match self.readiness.phase {
            crate::status::Phase::Stopped => ReadinessPhase::Stopped,
            crate::status::Phase::Starting => ReadinessPhase::Starting,
            crate::status::Phase::Waiting => ReadinessPhase::Waiting,
            crate::status::Phase::Listening => ReadinessPhase::Listening,
        };
        let route = match self.readiness.route {
            crate::status::Route::Unknown => RouteHealth::Unknown,
            crate::status::Route::ProviderUnavailable => RouteHealth::ProviderUnavailable,
            crate::status::Route::ProviderReady => RouteHealth::ProviderReady,
        };
        let facts = HubFacts {
            reachable: true,
            socket_error: None,
            running: true,
            peer_count: self.registry.peers().len(),
            has_service: self.readiness.managed,
            managed: Some(self.readiness.managed),
            phase: Some(phase),
            route: Some(route),
            intended: Some(self.readiness.requested.clone()),
            bound: self.listen.clone(),
            since: self.readiness.since,
            reason: self.readiness.reason.clone(),
            retry_at: self.readiness.retry_at,
            last_failure: self.readiness.last_failure.clone(),
            previous_listen: self.readiness.previous_listen.clone(),
            last_transition: self.view.last_transition.clone(),
        };
        let mut view = classify(&facts);
        if self.view.state != view.state || self.view.reason != view.reason {
            view.last_transition = Some(Transition { state: view.state, at: now, reason: view.reason.clone() });
        } else {
            view.last_transition = self.view.last_transition.clone();
        }
        view
    }

    /// Recompute the view after a listener transition and persist it.
    pub(crate) fn refresh_view(&mut self, now: u64) {
        let view = self.current_view(now);
        save_record(&self.files, &view);
        self.view = view;
    }
}
