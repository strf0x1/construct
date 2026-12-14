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
use rquickjs::{Function, Object};
use serde_json::Value;
use std::rc::Rc;
use std::sync::Arc;

pub(crate) struct WakeScript {
    compiled: Compiled,
    on: Vec<String>,
    pub(crate) origin: Origin,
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
        c.set("tools", tool::tools_obj(ctx, host.clone(), &inflight)?)?;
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
    Ok(call.wake)
}

/// Compile and dry-run a script: it must parse, export `onEvent`, and name
/// the triggers it handles in `wake.on`.
pub(crate) fn load(origin: &Origin, source: &str, limits: &Limits) -> Result<WakeScript, String> {
    let compiled = sandbox::compile(&origin.label, source)?;
    let on = sandbox::run(&compiled, limits, |ctx, ns| {
        let f: rquickjs::Value = ns.get("onEvent")?;
        if !f.is_function() {
            return Err(rquickjs::Exception::throw_message(ctx, "must export a function onEvent(event, ctx)"));
        }
        let meta: Option<Object> = ns.get("wake")?;
        let on: rquickjs::Value = match meta {
            Some(m) => m.get("on")?,
            None => rquickjs::Value::new_undefined(ctx.clone()),
        };
        let json = ctx.json_stringify(on)?.map(|s| s.to_string()).transpose()?;
        Ok(json)
    })?;
    let on = match on.as_deref().map(serde_json::from_str::<Value>) {
        Some(Ok(Value::String(s))) => vec![s],
        Some(Ok(Value::Array(a))) => a.into_iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
        _ => Vec::new(),
    };
    if on.is_empty() {
        return Err("must export const wake = { on: [\"<trigger>\", ...] }".into());
    }
    Ok(WakeScript { compiled, on, origin: origin.clone() })
}
