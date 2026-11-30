//! What both sources take from a `[[wakes]]` entry: how often to look, and
//! the `WakeEvent` they send. The design choice: trust is decided by the
//! caller, so a `log` source can pass `trusted = false` whatever the entry says.

use construct_core::config::WakeTriggerConfig;
use construct_core::wake::{SessionPolicy, WakeEvent, WakeTrust, next_id, now_ms};
use serde_json::Value;
use std::time::Duration;

/// How often a trigger looks when it does not say (`every`).
const POLL: Duration = Duration::from_secs(1);

pub(crate) fn poll_every(cfg: &WakeTriggerConfig) -> anyhow::Result<Duration> {
    Ok(cfg.every_duration().map_err(anyhow::Error::msg)?.filter(|d| !d.is_zero()).unwrap_or(POLL))
}

/// One event from `cfg`. `trusted` is never true for a `log` line.
pub(crate) fn event(cfg: &WakeTriggerConfig, kind: &str, trusted: bool, summary: String, data: Value) -> WakeEvent {
    WakeEvent {
        id: next_id(),
        source_kind: kind.into(),
        source_name: cfg.name.clone(),
        dedup_key: None,
        occurred_at: now_ms(),
        trust: WakeTrust::from_untrusted(!trusted),
        summary,
        data,
        trigger: cfg.name.clone(),
        session: SessionPolicy::parse(&cfg.session, &cfg.name),
        prompt: cfg.prompt.clone(),
        learn: cfg.learn,
        notes: Vec::new(),
        looked: Vec::new(),
    }
}
