//! The async side of `ctx.tools`, shared by every role that calls the
//! session's tools from JS (a tool script, a code-mode program): it runs the
//! script on a blocking thread and serves each `ctx.tools.call` it asks for
//! through the session's catalog, under the model's call.
//!
//! The design choice: what a script may call is fixed when its call starts
//! (the catalog's tools, minus scripts, `enable_tools` and the caller
//! itself), each child call runs through `Catalog::call_with` under the
//! model's call (`Call::child`) and is journaled as `Event::ChildTool`, and a
//! cancelled turn stops the script at its next instruction.

use super::bridge::{Ask, Host};
use crate::sandbox::Clock;
use construct_core::event::Event;
use construct_core::event::payload::ChildTool;
use construct_core::tools::{Call, Catalog, Ctx, ENABLE_TOOLS, Group, Tool};
use serde_json::Value;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::mpsc;

/// The most of a child call's output its journal row keeps, in bytes.
const ROW_OUTPUT_MAX: usize = 2 << 10;

/// Whether a call of `caller` may run `tool`: any tool but scripts,
/// `enable_tools` and `caller` itself. Code mode's `only` fronts exactly
/// these (`CodeMode::fronts`).
pub(crate) fn reachable(tool: &dyn Tool, caller: &str) -> bool {
    let name = tool.name();
    name != ENABLE_TOOLS && name != caller && tool.group() != Group::Scripts
}

/// What `ctx.tools` offers a call of `caller`. A child call carries no
/// catalog, so nothing it runs could run tools in turn.
fn callable(catalog: Option<&Catalog>, caller: &str) -> Vec<(String, Value)> {
    let Some(c) = catalog else { return Vec::new() };
    c.names()
        .into_iter()
        .filter_map(|n| c.get(&n))
        .filter(|t| reachable(t.as_ref(), caller))
        .map(|t| (t.name().to_string(), t.definition()))
        .collect()
}

/// Run `job` (the script) on a blocking thread with a `Host` for `caller`'s
/// call, serving its tool calls until it ends. At most `calls` tool calls.
pub(crate) async fn serve(
    ctx: &Ctx,
    call: &Call,
    caller: &str,
    calls: usize,
    job: impl FnOnce(Host) -> Result<String, String> + Send + 'static,
) -> Result<String, String> {
    let catalog = call.catalog();
    let (asks, mut asked) = mpsc::unbounded_channel::<Ask>();
    let clock = Arc::new(Clock::default());
    let host = Host { asks, callable: callable(catalog.as_deref(), caller), clock: clock.clone(), calls };
    let mut done = tokio::task::spawn_blocking(move || job(host));
    let mut cancel = ctx.cancel_signal();
    let mut watching = true;
    let mut n = 0u32;
    loop {
        tokio::select! {
            r = &mut done => break r.unwrap_or_else(|e| Err(format!("the script crashed: {e}"))),
            Some(ask) = asked.recv() => {
                n += 1;
                let answer = match &catalog {
                    Some(c) => child(c, ctx, call, n, &ask).await,
                    None => Err(("no_session".into(), "this call has no session to run tools in".into())),
                };
                let _ = ask.reply.send(answer);
            }
            changed = cancel.changed(), if watching => match changed {
                Ok(()) if *cancel.borrow() => clock.stop(),
                Ok(()) => {}
                Err(_) => watching = false,
            },
        }
    }
}

/// Run one `ctx.tools.call` under the model's call, and journal it. A
/// failure is its code and message.
async fn child(catalog: &Catalog, ctx: &Ctx, call: &Call, n: u32, ask: &Ask) -> Result<String, (String, String)> {
    let id = format!("{}.{n}", call.id);
    let t = Instant::now();
    let r = catalog.call_with(ctx, &call.child(&id), &ask.name, &ask.args).await;
    let (ok, text, code) = match &r {
        Ok(o) => (true, o.text.clone(), None),
        Err(e) => (false, e.message.clone(), Some(e.code.to_string())),
    };
    call.emit(Event::ChildTool(ChildTool {
        parent: call.id.clone(),
        id,
        name: ask.name.clone(),
        args: ask.args.clone(),
        ok,
        output: crate::bridge::cap(&text, ROW_OUTPUT_MAX),
        ms: t.elapsed().as_millis() as u64,
        code: code.clone(),
    }));
    match code {
        None => Ok(text),
        Some(code) => Err((code, text)),
    }
}
