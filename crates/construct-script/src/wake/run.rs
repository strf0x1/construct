//! Compiling, loading and running one wake script in QuickJS (#417, #436).
//!
//! The design choice: a wake script is compiled once on reload and evaluated
//! in a fresh QuickJS runtime per event; `ctx.state` commits only on a clean
//! return, and `ctx.tools` calls wait off the script's own clock.

use super::{Origin, status};
use crate::bridge::{self, Call};
use crate::sandbox::{self, Compiled, Limits};
use crate::state::{Store, Txn};
use crate::tool::{self, Host, Inflight};
use construct_core::config::{WakeRuntimeConfig, WakeTriggerConfig, parse_duration, validate_wakes};
use construct_core::lock::MutexRecover;
use rquickjs::Function;
use serde_json::Value;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(crate) struct WakeScript {
    compiled: Compiled,
    on: Vec<String>,
    pub(crate) origin: Origin,
    /// Default lane for events this script passes (`wake.session`).
    session: Option<String>,
    /// Minimum time between the wakes this script lets through (`wake.cooldown`).
    cooldown: Option<Duration>,
    /// In-memory timestamp of the last wake this script let through.
    last_wake: Mutex<Option<Instant>>,
}

impl WakeScript {
    pub(super) fn handles(&self, trigger: &str) -> bool {
        self.on.iter().any(|t| t == "*" || t == trigger)
    }
}

/// One script on one event, on a blocking thread: the argument of its
/// `ctx.wake`, if it called it. State is committed only on a clean return.
pub(super) fn run(
    label: &str,
    key: &str,
    script: &WakeScript,
    store: Result<Arc<Store>, String>,
    limits: &Limits,
    arg: String,
    host: Host,
) -> Result<Option<Value>, String> {
    let call = Call::new(store.map(|s| Txn::new(s, key)), limits.output);
    let clock = host.clock.clone();
    let host = Rc::new(host);
    sandbox::run_clocked(&script.compiled, limits, &clock, |ctx, ns| {
        let on_event: Function = ns.get("onEvent")?;
        let ev = ctx.json_parse(arg)?;
        let inflight = Rc::new(Inflight::new());
        let _clear = inflight.clear_on_drop();
        let c = bridge::wake_ctx(ctx, &call)?;
        c.set(bridge::WAKE_CTX_MEMBERS[3].name, tool::tools_obj(ctx, host.clone(), &inflight)?)?;
        tool::drive(ctx, on_event.call((ev, c))?, &inflight, &host.answers, &host.clock)?;
        Ok(())
    })?;
    drop(host);
    let call = Rc::try_unwrap(call).map_err(|_| "the script kept its ctx".to_string())?.into_inner();
    for line in &call.logs {
        status(&format!("{label}: {line}"));
    }
    // An unopenable store only matters to a script that used it, and that one threw.
    if let Ok(txn) = call.state {
        txn.commit()?;
    }
    let mut wake = call.wake;
    if let Some(w) = wake.as_mut() {
        if let Some(s) = &script.session
            && w.get("session").and_then(Value::as_str).is_none()
            && let Some(obj) = w.as_object_mut()
        {
            obj.insert("session".into(), Value::String(s.clone()));
        }
        if let Some(cooldown) = script.cooldown.filter(|d| !d.is_zero()) {
            let now = Instant::now();
            let mut last = script.last_wake.lock_recover();
            if last.is_some_and(|t| now.duration_since(t) < cooldown) {
                return Ok(None);
            }
            *last = Some(now);
        }
    }
    Ok(wake)
}

/// Compile and dry-run a script: it must parse, export `onEvent`, and name
/// the triggers it handles in `wake.on`. Optional `wake.session` and
/// `wake.cooldown` must validate as config values do.
pub(crate) fn load(origin: &Origin, source: &str, limits: &Limits) -> Result<WakeScript, String> {
    let compiled = sandbox::compile(&origin.label, source)?;
    let meta = sandbox::run(&compiled, limits, |ctx, ns| {
        let f: rquickjs::Value = ns.get("onEvent")?;
        if !f.is_function() {
            return Err(rquickjs::Exception::throw_message(ctx, "must export a function onEvent(event, ctx)"));
        }
        let meta: rquickjs::Value = ns.get("wake")?;
        ctx.json_stringify(meta)?.map(|s| s.to_string()).transpose()
    })?;
    let meta: Value = meta.as_deref().and_then(|m| serde_json::from_str(m).ok()).unwrap_or(Value::Null);
    if !meta.is_null() && !meta.is_object() {
        return Err("wake must be an object: { on: [...], session?, cooldown? }".into());
    }
    let on = match meta.get("on") {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
        _ => Vec::new(),
    };
    if on.is_empty() {
        return Err("must export const wake = { on: [\"<trigger>\", ...] }".into());
    }
    let session = match meta.get("session") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let trigger =
                WakeTriggerConfig { name: "wake".into(), kind: "cli".into(), session: s.clone(), ..Default::default() };
            validate_wakes(&WakeRuntimeConfig::default(), &[trigger]).map_err(|e| format!("wake.session: {e}"))?;
            Some(s.clone())
        }
        Some(_) => {
            return Err(
                "wake.session must be a string (\"fresh\", \"dedicated\", \"dedicated:<lane>\", or \"shared\")".into(),
            );
        }
    };
    let cooldown = match meta.get("cooldown") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(parse_duration(s).map_err(|e| format!("wake.cooldown: {e}"))?),
        Some(_) => return Err("wake.cooldown must be a duration string like \"10s\"".into()),
    };
    Ok(WakeScript { compiled, on, origin: origin.clone(), session, cooldown, last_wake: Mutex::new(None) })
}
