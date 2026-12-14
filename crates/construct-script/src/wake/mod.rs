//! Wake scripts: JS filters over `[[wakes]]` triggers that run before any
//! model call (ADR 0079, #417). A script in `$CONSTRUCT_HOME/scripts/wakes/`
//! exports which triggers it handles and an `onEvent` function:
//!
//! ```js
//! export const wake = { on: ["disk"] };          // trigger names, or "*"
//! export async function onEvent(event, ctx) {
//!   const n = (ctx.state.get("n") ?? 0) + 1;
//!   ctx.state.set("n", n);
//!   if (n >= 3) ctx.wake({ summary: `disk noisy ${n} times` });
//! }
//! ```
//!
//! An event a script handles reaches a session only if `onEvent` calls
//! `ctx.wake`; otherwise it is dropped at zero tokens. Before deciding, a
//! script may take a look with `ctx.tools` (`await ctx.tools.read({ path })`):
//! read-only tools only, a few calls per event (`tool/readonly.rs`), each
//! journaled as a `child_tool` row under the event in the session it wakes. The design choices: a
//! script that throws or runs out of time drops the event (it was put there
//! to keep noise out), and a wake can make an event untrusted but never
//! trusted. Only the operator's home directory and a project's approved kit
//! are read: a project's `.construct/scripts/` is writable by the agent, so
//! its scripts load only from the kit a proposal installs them in (#436).

mod event;
mod project;

pub(crate) use project::{Origin, approved_dir, check, operator_dir, operator_has};

use crate::bridge::{self, Call};
use crate::reload::{Change, Library};
use crate::sandbox::{self, Compiled, Limits};
use crate::state::{Store, Txn};
use crate::tool::{self, Host, Inflight, WakeTools};
use async_trait::async_trait;
use construct_core::config::{Paths, ScriptConfig};
use construct_core::wake::{FilterDecision, WakeEvent, WakeFilter, WakeNote};
use event::{event_json, woken};
use rquickjs::{Function, Object};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard};

/// The `class` of the notes a wake script leaves in a session's journal.
pub const NOTE_CLASS: &str = "script";
/// A new version of a script failed to load (the previous one, if any, runs on).
pub const RELOAD_FAILED: &str = "reload_failed";
/// A script threw or broke a limit while handling an event (it was dropped).
pub const EVENT_FAILED: &str = "event_failed";
/// The longest note detail, in bytes.
const NOTE_MAX: usize = 300;

/// The `WakeFilter` the binary's `script` feature registers.
#[derive(Clone)]
pub struct WakeScripts {
    pub(crate) inner: Arc<Mutex<Inner>>,
}

pub(crate) struct Inner {
    pub(crate) library: Library<WakeScript>,
    /// Each project's approved copies, by kit (#436).
    pub(crate) projects: BTreeMap<PathBuf, Library<WakeScript>>,
    state_file: PathBuf,
    store: Option<Arc<Store>>,
    pub(crate) limits: Limits,
    /// What `ctx.tools` reaches; none until the host attaches them.
    tools: Option<WakeTools>,
    /// Notes per script, keyed by origin, waiting for the next event that
    /// script passes.
    notes: BTreeMap<String, Vec<WakeNote>>,
}

pub(crate) struct WakeScript {
    compiled: Compiled,
    on: Vec<String>,
    pub(crate) origin: Origin,
}

impl WakeScript {
    fn handles(&self, trigger: &str) -> bool {
        self.on.iter().any(|t| t == "*" || t == trigger)
    }
}

impl WakeScripts {
    /// Scripts under this home's `scripts/wakes/`, state in
    /// `scripts/state.sqlite`, under the `[script.wakes]` ceilings (#436).
    pub fn for_home(paths: &Paths, script: &ScriptConfig) -> Self {
        let root = paths.home.join("scripts");
        let limits = Limits::from_cfg(script.wakes.memory_mb, &script.wakes.timeout, script.wakes.output_kb)
            .unwrap_or_else(|e| {
                status(&format!("script.wakes: {e}; using the defaults"));
                Limits::default()
            });
        Self::new(root.join("wakes"), root.join("state.sqlite"), limits)
    }

    pub fn new(dir: PathBuf, state_file: PathBuf, limits: Limits) -> Self {
        let inner = Inner {
            library: Library::new(dir),
            projects: BTreeMap::new(),
            state_file,
            store: None,
            limits,
            tools: None,
            notes: BTreeMap::new(),
        };
        Self { inner: Arc::new(Mutex::new(inner)) }
    }

    /// Give every script `ctx.tools` over `tools`, from the next event on.
    /// Every clone sees it (the bus's filter is one).
    pub fn set_tools(&self, tools: WakeTools) {
        self.locked().tools = Some(tools);
    }

    fn locked(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    async fn run(&self, event: WakeEvent) -> FilterDecision {
        // Between firings is the boundary: reload before this event, never during.
        let (inner, trigger) = (self.inner.clone(), event.trigger.clone());
        let scripts = tokio::task::spawn_blocking(move || {
            let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
            g.reload();
            let mut picked: Vec<Arc<WakeScript>> = Vec::new();
            for (_, s) in g.library.iter() {
                if s.handles(&trigger) {
                    picked.push(s.clone());
                }
            }
            // A project's script never shadows the operator's name (#436).
            for lib in g.projects.values() {
                for (_, s) in lib.iter() {
                    if !g.library.is_live(&s.origin.name) && s.handles(&trigger) {
                        picked.push(s.clone());
                    }
                }
            }
            picked
        });
        // A panic in the filter is a bug here, not a reason to lose the event.
        let Ok(scripts): Result<Vec<Arc<WakeScript>>, _> = scripts.await else {
            return FilterDecision::pass(event);
        };
        let mut current = event;
        let mut handled = Vec::new();
        for script in scripts {
            match self.call(&script, &current).await {
                Ok(Some(next)) => current = next,
                Ok(None) => return FilterDecision::Drop,
                Err(e) => {
                    let detail = format!("{} dropped {:?}: {e}", script.origin.label, current.trigger);
                    self.locked().note(&script.origin.key, EVENT_FAILED, detail);
                    return FilterDecision::Drop;
                }
            }
            handled.push(script.origin.key.clone());
        }
        let mut g = self.locked();
        for key in handled {
            current.notes.extend(g.notes.remove(&key).unwrap_or_default());
        }
        FilterDecision::pass(current)
    }

    /// Run one script on one event, serving its tool calls: `Some` is the
    /// event to pass on, carrying the calls it made.
    async fn call(&self, script: &Arc<WakeScript>, event: &WakeEvent) -> Result<Option<WakeEvent>, String> {
        let (store, limits, tools) = {
            let mut g = self.locked();
            (g.store(), g.limits, g.tools.clone())
        };
        let script = script.clone();
        let (label, key, arg) = (script.origin.label.clone(), script.origin.key.clone(), event_json(event).to_string());
        let job = move |host: Host| run(&label, &key, &script, store, &limits, arg, host);
        let (wake, looked) = match tools {
            Some(t) => t.serve(&event.id, job).await,
            None => {
                let r = tokio::task::spawn_blocking(move || job(Host::idle())).await;
                (r.unwrap_or_else(|e| Err(format!("the script crashed: {e}"))), Vec::new())
            }
        };
        Ok(wake?.map(|w| {
            let mut out = woken(event, &w);
            for mut row in looked {
                row.id = format!("{}.{}", event.id, out.looked.len() + 1);
                out.looked.push(row);
            }
            out
        }))
    }
}

#[async_trait]
impl WakeFilter for WakeScripts {
    async fn filter(&self, event: WakeEvent) -> FilterDecision {
        self.run(event).await
    }
}

impl Inner {
    /// Re-read the directory, reporting what changed. Called between
    /// firings, and by a push or removal from the hub (`push.rs`); a script
    /// already running on an event keeps the version it started with.
    pub(crate) fn reload(&mut self) {
        let limits = self.limits;
        let operator: Vec<Change> = self.library.refresh(|name, src| load(&Origin::operator(name), src, &limits));
        let projects: Vec<(PathBuf, Vec<Change>)> = self
            .projects
            .iter_mut()
            .map(|(kit, lib)| (kit.clone(), lib.refresh(|name, src| load(&Origin::project(name, kit), src, &limits))))
            .collect();
        for change in operator {
            self.report(change, Origin::operator);
        }
        for (kit, changes) in projects {
            for change in changes {
                self.report(change, |name| Origin::project(name, &kit));
            }
        }
    }

    fn report(&mut self, change: Change, origin: impl Fn(&str) -> Origin) {
        match change {
            Change::Loaded { name } => status(&format!("loaded {}", origin(&name).label)),
            Change::Removed { name } => status(&format!("removed {}", origin(&name).label)),
            Change::Failed { name, error, kept } => {
                let o = origin(&name);
                let tail = if kept { "keeping the previous version" } else { "not loaded" };
                self.note(&o.key, RELOAD_FAILED, format!("{}: {error}; {tail}", o.label));
            }
        }
    }

    fn note(&mut self, script: &str, kind: &str, detail: String) {
        status(&detail);
        let detail = bridge::cap(&detail, NOTE_MAX);
        let list = self.notes.entry(script.to_string()).or_default();
        // A script failing on every tick leaves one note per kind until it passes.
        if !list.iter().any(|n| n.kind == kind) {
            list.push(WakeNote { class: NOTE_CLASS.into(), kind: kind.into(), detail });
        }
    }

    fn store(&mut self) -> Result<Arc<Store>, String> {
        if let Some(s) = &self.store {
            return Ok(s.clone());
        }
        let s = Store::open(&self.state_file)?;
        self.store = Some(s.clone());
        Ok(s)
    }
}

/// One script on one event, on a blocking thread: the argument of its
/// `ctx.wake`, if it called it. State is committed only on a clean return.
fn run(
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

fn status(line: &str) {
    eprintln!("construct: script {line}");
}
