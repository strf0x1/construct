//! The async side of `ctx.tools`, shared by every role that calls the
//! session's tools from JS (a tool script, a code-mode program): it runs the
//! script on a blocking thread and serves the `ctx.tools` calls it asks for
//! through the session's catalog, under the model's call.
//!
//! The design choice: what a script may call is fixed when its call starts
//! (the catalog's tools, minus scripts, `enable_tools` and the caller
//! itself), each child call runs through `Catalog::call_with` under the
//! model's call (`Call::child`) and is journaled as `Event::ChildTool`, and a
//! cancelled turn stops the script at its next instruction. Children run at
//! the same time as the agent runs the model's own calls: read-only tools
//! together, and a tool that changes things alone, after every call asked
//! before it (a fair lock taken in the order asked), at most the role's
//! `parallel` at once. The script's answer is returned only once every
//! call it asked for has ended, awaited or not.

use super::bridge::{Ask, Host};
use super::inflight::{Answer, Got};
use crate::sandbox::Clock;
use construct_core::event::Event;
use construct_core::event::payload::{ChildTool, ChildToolStart};
use construct_core::tools::{Call, Catalog, Ctx, ENABLE_TOOLS, Group, Tool, program_definition};
use futures::stream::{FuturesUnordered, StreamExt};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::{RwLock, mpsc};

/// The most of a child call's output its journal row keeps, in bytes.
const ROW_OUTPUT_MAX: usize = 2 << 10;
/// The most child calls one script runs at once, for a role that does not
/// configure its own (#436); more wait their turn.
pub const PARALLEL_MAX: usize = 8;

/// Whether a call of `caller` may run `tool`: any tool but scripts,
/// `enable_tools` and `caller` itself. Code mode's `only` fronts exactly
/// these (`CodeMode::fronts`).
pub(crate) fn reachable(tool: &dyn Tool, caller: &str) -> bool {
    let name = tool.name();
    name != ENABLE_TOOLS && name != caller && tool.group() != Group::Scripts
}

/// What `ctx.tools` offers a call of `caller`, each tool with its
/// `returns`. A child call carries no catalog, so nothing it runs could run
/// tools in turn.
pub(crate) fn callable(catalog: Option<&Catalog>, caller: &str) -> Vec<(String, Value)> {
    let Some(c) = catalog else { return Vec::new() };
    c.names()
        .into_iter()
        .filter_map(|n| c.get(&n))
        .filter(|t| reachable(t.as_ref(), caller))
        .map(|t| (t.name().to_string(), program_definition(t.as_ref())))
        .collect()
}

/// Run `job` (the script) on a blocking thread with a `Host` for `caller`'s
/// call, serving its tool calls until it has ended and so have they. At
/// most `calls` tool calls, `parallel` at once.
pub(crate) async fn serve(
    ctx: &Ctx,
    call: &Call,
    caller: &str,
    calls: usize,
    parallel: usize,
    job: impl FnOnce(Host) -> Result<String, String> + Send + 'static,
) -> Result<String, String> {
    let catalog = call.catalog();
    let callable = callable(catalog.as_deref(), caller);
    serve_on(catalog.as_deref(), callable, ctx, call, calls, parallel, job).await.0
}

/// `serve` over a given catalog and set of `callable` tools, for a role with
/// no model call to hang them on (a wake filter, #435): what `job` returned,
/// and the `ChildTool` row of each call, in the order they ended. The rows
/// are also emitted on `call`, which journals them when it has a session.
pub(crate) async fn serve_on<R: Send + 'static>(
    catalog: Option<&Catalog>,
    callable: Vec<(String, Value)>,
    ctx: &Ctx,
    call: &Call,
    calls: usize,
    parallel: usize,
    job: impl FnOnce(Host) -> Result<R, String> + Send + 'static,
) -> (Result<R, String>, Vec<ChildTool>) {
    let (asks, mut asked) = mpsc::unbounded_channel::<Ask>();
    let (answer, answers) = mpsc::unbounded_channel::<(u64, Answer)>();
    let clock = Arc::new(Clock::default());
    let host = Host { asks, answers: RefCell::new(answers), callable, clock: clock.clone(), calls };
    let mut done = tokio::task::spawn_blocking(move || job(host));
    let mut cancel = ctx.cancel_signal();
    let (mut watching, mut open) = (true, true);
    let order = RwLock::new(());
    let mut queued: VecDeque<Ask> = VecDeque::new();
    let mut running = FuturesUnordered::new();
    let (mut result, mut rows) = (None, Vec::new());
    loop {
        while running.len() < parallel.max(1)
            && let Some(ask) = queued.pop_front()
        {
            running.push(child(catalog, ctx, call, &order, ask));
        }
        if result.is_some() && !open && queued.is_empty() && running.is_empty() {
            break;
        }
        tokio::select! {
            r = &mut done, if result.is_none() => {
                result = Some(r.unwrap_or_else(|e| Err(format!("the script crashed: {e}"))));
            }
            ask = asked.recv(), if open => match ask {
                Some(ask) => queued.push_back(ask),
                None => open = false,
            },
            Some((id, a, row)) = running.next(), if !running.is_empty() => {
                rows.extend(row);
                // The script may have ended without awaiting this one.
                let _ = answer.send((id, a));
            }
            changed = cancel.changed(), if watching => match changed {
                Ok(()) if *cancel.borrow() => clock.stop(),
                Ok(()) => {}
                Err(_) => watching = false,
            },
        }
    }
    (result.unwrap_or_else(|| Err("the script never ended".into())), rows)
}

/// One child call in its turn: read-only beside others, anything else
/// alone; its id and answer.
async fn child(
    catalog: Option<&Catalog>,
    ctx: &Ctx,
    call: &Call,
    order: &RwLock<()>,
    ask: Ask,
) -> (u64, Answer, Option<ChildTool>) {
    let Some(c) = catalog else {
        return (ask.id, Err(("no_session".into(), "this call has no session to run tools in".into())), None);
    };
    let (answer, row) = if c.readonly(&ask.name) {
        let _turn = order.read().await;
        run(c, ctx, call, &ask).await
    } else {
        let _turn = order.write().await;
        run(c, ctx, call, &ask).await
    };
    (ask.id, answer, Some(row))
}

/// Run one `ctx.tools.call` under the model's call, and journal it. A tool
/// that declares `returns` gives its value, also for a failure that carries
/// one (a command that exited non-zero); any other failure is its code and
/// message. The journal row is the text either way; it is emitted on `call`
/// and returned.
async fn run(catalog: &Catalog, ctx: &Ctx, call: &Call, ask: &Ask) -> (Answer, ChildTool) {
    let id = format!("{}.{}", call.id, ask.id);
    let (parent, name, args) = (call.id.clone(), ask.name.clone(), ask.args.clone());
    call.stream(Event::ChildToolStart(ChildToolStart { parent, id: id.clone(), name, args }));
    let t = Instant::now();
    let typed = catalog.get(&ask.name).is_some_and(|t| t.returns().is_some());
    let r = catalog.call_with(ctx, &call.child(&id), &ask.name, &ask.args).await;
    let (ok, text, code, value) = match r {
        Ok(o) => (true, o.text, None, o.value),
        Err(e) => (false, e.message, Some(e.code.to_string()), e.value.map(|v| *v)),
    };
    let row = ChildTool {
        parent: call.id.clone(),
        id,
        name: ask.name.clone(),
        args: ask.args.clone(),
        ok,
        output: crate::bridge::cap(&text, ROW_OUTPUT_MAX),
        ms: t.elapsed().as_millis() as u64,
        code: code.clone(),
    };
    call.emit(Event::ChildTool(row.clone()));
    let answer = match (value.filter(|_| typed), code) {
        (Some(v), _) => Ok(Got::Value(v)),
        (None, None) => Ok(Got::Text(text)),
        (None, Some(code)) => Err((code, text)),
    };
    (answer, row)
}
