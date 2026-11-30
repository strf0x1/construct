//! A wake event as a script sees it: the `event` `onEvent` gets, and the
//! event a `ctx.wake({ summary?, data?, session?, untrusted? })` passes on.
//!
//! The design choice: a wake can make an event untrusted but never trusted.

use construct_core::wake::{SessionPolicy, WakeEvent, WakeTrust};
use serde_json::{Value, json};

/// What `onEvent` sees as its `event`.
pub(super) fn event_json(e: &WakeEvent) -> Value {
    json!({
        "id": e.id,
        "trigger": e.trigger,
        "kind": e.source_kind,
        "source": e.source_name,
        "summary": e.summary,
        "data": e.data,
        "occurredAt": e.occurred_at,
        "untrusted": e.trust.is_untrusted(),
    })
}

/// The event a `ctx.wake({ summary?, data?, session?, untrusted? })` passes on.
pub(super) fn woken(e: &WakeEvent, w: &Value) -> WakeEvent {
    let mut out = e.clone();
    if let Some(s) = w.get("summary").and_then(Value::as_str) {
        out.summary = s.to_string();
    }
    if let Some(d) = w.get("data") {
        out.data = d.clone();
    }
    if let Some(s) = w.get("session").and_then(Value::as_str) {
        out.session = SessionPolicy::parse(s, &e.trigger);
    }
    let untrusted = w.get("untrusted").and_then(Value::as_bool).unwrap_or(false);
    out.trust = WakeTrust::from_untrusted(e.trust.is_untrusted() || untrusted);
    out
}
