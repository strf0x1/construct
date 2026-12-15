//! Listener readiness (#528). A running service may lack a listener, and
//! a bound local socket says nothing about a tunnel's external reachability.

use super::left;
use crate::files::{Files, Installation};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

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

    pub(super) fn render(&self, out: &mut String, now: u64) {
        if !self.managed {
            return;
        }
        let phase = match self.phase {
            Phase::Stopped => "stopped (construct hub start)",
            Phase::Starting => "starting",
            Phase::Waiting => "waiting",
            Phase::Listening => "listening",
        };
        let route = match self.route {
            Route::Unknown => "route unknown",
            Route::ProviderReady => "provider ready",
            Route::ProviderUnavailable => "provider unavailable",
        };
        let _ = writeln!(out, "service: {phase} · {} · {route}", self.requested);
        if let Some(reason) = &self.reason {
            let _ = writeln!(out, "reason: {reason}");
        } else if let Some(last) = &self.last_failure {
            let _ = writeln!(out, "last failure: {last}");
        }
        if let Some(at) = self.retry_at {
            let _ = writeln!(out, "retry in {}", left(at.saturating_sub(now)));
        }
        if let Some(previous) = &self.previous_listen {
            let _ = writeln!(out, "address changed from {previous}; update peers that still dial it");
        }
    }
}
