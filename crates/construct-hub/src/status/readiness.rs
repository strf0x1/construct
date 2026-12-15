//! Listener readiness (#528). A running service may lack a listener, and
//! a bound local socket says nothing about a tunnel's external reachability.

use crate::files::{Files, Installation};
use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Stopped,
    Starting,
    Waiting,
    Listening,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    Unknown,
    ProviderUnavailable,
    ProviderReady,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Readiness {
    pub managed: bool,
    pub requested: String,
    pub phase: Phase,
    pub route: Route,
    pub since: Option<u64>,
    pub reason: Option<String>,
    pub retry_at: Option<u64>,
    pub last_failure: Option<String>,
    pub previous_listen: Option<String>,
}

impl Readiness {
    pub(crate) fn starting(requested: String, managed: bool, now: u64) -> Self {
        Self {
            managed,
            requested,
            phase: Phase::Starting,
            route: Route::Unknown,
            since: Some(now),
            reason: None,
            retry_at: None,
            last_failure: None,
            previous_listen: None,
        }
    }

    pub(super) fn offline(files: &Files) -> Result<Option<Self>> {
        let Some(job) = Installation::load(files)? else { return Ok(None) };
        let reason = job.identity(files).err().map(|e| format!("{e:#}"));
        Ok(Some(Self { phase: Phase::Stopped, since: None, reason, ..Self::starting(job.listen, true, 0) }))
    }

    pub(crate) fn waiting(&mut self, route: Route, reason: String, now: u64, retry_at: u64) {
        if self.phase != Phase::Waiting || self.reason.as_ref() != Some(&reason) {
            self.since = Some(now);
            eprintln!("construct hub: {reason}; retrying");
        }
        self.phase = Phase::Waiting;
        self.route = route;
        self.last_failure = Some(reason.clone());
        self.reason = Some(reason);
        self.retry_at = Some(retry_at);
    }

    pub(crate) fn listening(&mut self, route: Route, now: u64) {
        self.phase = Phase::Listening;
        self.route = route;
        self.since = Some(now);
        self.reason = None;
        self.retry_at = None;
    }
}
