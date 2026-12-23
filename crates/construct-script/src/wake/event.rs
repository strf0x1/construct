//! A wake event as a script sees it: the `event` `onEvent` gets, and the
//! event a `ctx.wake({ summary?, data?, session?, untrusted? })` passes on.
//!
//! The design choice: a wake can make an event untrusted but never trusted.

use crate::bridge::Member;
use construct_core::wake::{SessionPolicy, WakeEvent, WakeTrust};
use serde_json::{Value, json};

/// Fields on the `event` object passed to `onEvent(event, ctx)`, bound by
/// `event_json` and rendered by `docs` (#584).
pub(crate) const EVENT_FIELDS: &[Member] = &[
    Member { name: "id", signature: "id: string", doc: "Unique event id." },
    Member { name: "trigger", signature: "trigger: string", doc: "Configured `[[wakes]]` trigger name." },
    Member {
        name: "kind",
        signature: "kind: string",
        doc: "Source kind (for example `cli`, `file`, `log`, `webhook`).",
    },
    Member { name: "source", signature: "source: string", doc: "Source name that produced the event." },
    Member { name: "summary", signature: "summary: string", doc: "Short human-readable summary of the event." },
    Member { name: "data", signature: "data: unknown", doc: "Structured JSON payload from the trigger." },
    Member {
        name: "occurredAt",
        signature: "occurredAt: number",
        doc: "Event timestamp in milliseconds since the Unix epoch.",
    },
    Member {
        name: "untrusted",
        signature: "untrusted: boolean",
        doc: "Whether the event came from an untrusted source.",
    },
];

/// Fields accepted by `ctx.wake(opts)`, read by `woken` and rendered by `docs` (#584).
pub(crate) const WAKE_OPTIONS_FIELDS: &[Member] = &[
    Member { name: "summary", signature: "summary?: string", doc: "Replace the event summary shown to the session." },
    Member { name: "data", signature: "data?: unknown", doc: "Replace the structured JSON payload." },
    Member {
        name: "session",
        signature: "session?: string",
        doc: "Session lane policy: `\"fresh\"`, `\"dedicated\"`, `\"dedicated:<lane>\"`, or `\"shared\"`.",
    },
    Member {
        name: "untrusted",
        signature: "untrusted?: boolean",
        doc: "Mark the event untrusted (a wake script can make an event untrusted, never trusted).",
    },
];

/// What `onEvent` sees as its `event`.
pub(crate) fn event_json(e: &WakeEvent) -> Value {
    json!({
        EVENT_FIELDS[0].name: e.id,
        EVENT_FIELDS[1].name: e.trigger,
        EVENT_FIELDS[2].name: e.source_kind,
        EVENT_FIELDS[3].name: e.source_name,
        EVENT_FIELDS[4].name: e.summary,
        EVENT_FIELDS[5].name: e.data,
        EVENT_FIELDS[6].name: e.occurred_at,
        EVENT_FIELDS[7].name: e.trust.is_untrusted(),
    })
}

/// The event a `ctx.wake({ summary?, data?, session?, untrusted? })` passes on.
pub(super) fn woken(e: &WakeEvent, w: &Value) -> WakeEvent {
    let mut out = e.clone();
    if let Some(s) = w.get(WAKE_OPTIONS_FIELDS[0].name).and_then(Value::as_str) {
        out.summary = s.to_string();
    }
    if let Some(d) = w.get(WAKE_OPTIONS_FIELDS[1].name) {
        out.data = d.clone();
    }
    if let Some(s) = w.get(WAKE_OPTIONS_FIELDS[2].name).and_then(Value::as_str) {
        out.session = SessionPolicy::parse(s, &e.trigger);
    }
    let untrusted = w.get(WAKE_OPTIONS_FIELDS[3].name).and_then(Value::as_bool).unwrap_or(false);
    out.trust = WakeTrust::from_untrusted(e.trust.is_untrusted() || untrusted);
    out
}
