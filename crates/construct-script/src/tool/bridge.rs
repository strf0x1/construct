//! `ctx` for a tool script: `ctx.tools` beside the shared `state` and `log`.
//!
//! The design choice: the script runs on its own thread and never holds the
//! session. `ctx.tools.call` hands the request to the async side that does
//! (`Ask`) and returns a promise at once, so the tool runs with the
//! session's own permissions, sandbox and journal, and calls a script
//! starts before awaiting any run at the same time (`inflight.rs` settles
//! them, `host.rs` runs them). Waiting for answers is off the script's
//! clock: a long shell call does not count against its time limit. Unlike
//! `ctx.wake`, a tool call acts at once: a script that throws after one has
//! still run it.
//!
//! What a call gives back is the same for every role: a promise of the
//! tool's text, or one rejected with a `ToolCallError` carrying `code`,
//! `tool` and the message. A command that ran and exited non-zero is not an
//! error to the program: its output comes back with its `[exit N]` line, so
//! a failing test run does not abort the program that ran it. Each tool is
//! also a method, `ctx.tools.read({ path })`, the form models write
//! unprompted.

use super::inflight::{Answer, Inflight};
use crate::bridge::{self, Call, LOG_MEMBER, Member};
use crate::sandbox::Clock;
use rquickjs::function::Opt;
use rquickjs::{Ctx, Function, Object, Promise, Value};
use serde_json::Value as Json;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use tokio::sync::mpsc;

/// Built-in methods on `ctx.tools`, bound by `tools_obj` and rendered by `docs`.
/// No tool's method may hide these.
pub(crate) const TOOLS_OWN_MEMBERS: &[Member] = &[
    Member { name: "list", signature: "list(): string[]", doc: "Names of the tools this script may call." },
    Member {
        name: "describe",
        signature: "describe(name: string): ToolDefinition",
        doc: "Full JSON definition (parameters and optional `returns` schema) of a callable tool.",
    },
    Member {
        name: "call",
        signature: "call(name: string, args?: Record<string, unknown>): Promise<unknown>",
        doc: "Invoke a callable tool by name; resolves to its typed `returns` value or text output, and rejects with `ToolCallError` on failure.",
    },
];

/// Members of `ctx` for a tool script (`tool_ctx`), rendered by `docs`.
pub(crate) const TOOL_CTX_MEMBERS: &[Member] = &[
    Member {
        name: "state",
        signature: "state: State",
        doc: "Per-script persistent JSON state; commits only on a clean return.",
    },
    LOG_MEMBER,
    Member {
        name: "tools",
        signature: "tools: Tools",
        doc: "Callable tools in this session; each tool is also a method on `ctx.tools`.",
    },
];

/// Whether `name` is one of `ctx.tools`'s own built-in methods.
pub(crate) fn is_own_tool_method(name: &str) -> bool {
    TOOLS_OWN_MEMBERS.iter().any(|m| m.name == name)
}

/// One `ctx.tools.call` for the async side to run; its answer comes back
/// on `Host::answers` under the same `id`.
pub struct Ask {
    pub id: u64,
    pub name: String,
    pub args: String,
}

/// What `ctx.tools` reaches: the tools a script may call (name and
/// definition), the way to ask for one, and where answers arrive.
pub struct Host {
    pub asks: mpsc::UnboundedSender<Ask>,
    pub answers: RefCell<mpsc::UnboundedReceiver<(u64, Answer)>>,
    pub callable: Vec<(String, Json)>,
    pub clock: Arc<Clock>,
    /// The most tools one run may call.
    pub calls: usize,
}

impl Host {
    /// A host with no tools to call: `ctx.tools` lists none and every call
    /// is refused (a wake script with no `WakeTools` attached).
    pub fn idle() -> Self {
        let (asks, _) = mpsc::unbounded_channel();
        let (_, answers) = mpsc::unbounded_channel();
        Self { asks, answers: RefCell::new(answers), callable: Vec::new(), clock: Arc::default(), calls: 0 }
    }
}

/// `ctx` for a tool script.
pub fn tool_ctx<'js>(
    ctx: &Ctx<'js>,
    call: &Rc<RefCell<Call>>,
    host: Rc<Host>,
    inflight: &Rc<Inflight<'js>>,
) -> rquickjs::Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    obj.set(TOOL_CTX_MEMBERS[0].name, bridge::state_obj(ctx, call)?)?;
    obj.set(TOOL_CTX_MEMBERS[1].name, bridge::log_fn(ctx, call)?)?;
    obj.set(TOOL_CTX_MEMBERS[2].name, tools_obj(ctx, host, inflight)?)?;
    Ok(obj)
}

/// `ctx.tools`: `list`, `describe`, `call`, and each tool as a method.
pub(crate) fn tools_obj<'js>(
    ctx: &Ctx<'js>,
    host: Rc<Host>,
    inflight: &Rc<Inflight<'js>>,
) -> rquickjs::Result<Object<'js>> {
    let tools = Object::new(ctx.clone())?;
    let h = host.clone();
    let list = Function::new(ctx.clone(), move |ctx: Ctx<'js>| -> rquickjs::Result<Value<'js>> {
        let names: Vec<&str> = h.callable.iter().map(|(n, _)| n.as_str()).collect();
        ctx.json_parse(serde_json::to_string(&names).unwrap_or_else(|_| "[]".into()))
    })?;
    tools.set(TOOLS_OWN_MEMBERS[0].name, list)?;

    let h = host.clone();
    let describe = Function::new(ctx.clone(), move |ctx: Ctx<'js>, name: String| -> rquickjs::Result<Value<'js>> {
        match h.callable.iter().find(|(n, _)| *n == name) {
            Some((_, def)) => ctx.json_parse(def.to_string()),
            None => Err(unknown(&ctx, &h, &name)),
        }
    })?;
    tools.set(TOOLS_OWN_MEMBERS[1].name, describe)?;

    let call = {
        let (host, inflight) = (host.clone(), inflight.clone());
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, name: String, args: Opt<Value<'js>>| -> rquickjs::Result<Promise<'js>> {
                invoke(&ctx, &host, &inflight, &name, args.0)
            },
        )?
    };
    tools.set(TOOLS_OWN_MEMBERS[2].name, call)?;
    for (name, _) in host.callable.iter().filter(|(n, _)| !is_own_tool_method(n)) {
        let (host, inflight, tool) = (host.clone(), inflight.clone(), name.clone());
        let method = Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Opt<Value<'js>>| {
            invoke(&ctx, &host, &inflight, &tool, args.0)
        })?;
        tools.set(name.as_str(), method)?;
    }
    Ok(tools)
}

/// A promise already rejected with what `refused` threw, so a call refused
/// before it starts rejects (and `Promise.allSettled` sees it) instead of
/// throwing where it was made.
fn rejected<'js>(ctx: &Ctx<'js>, refused: rquickjs::Error) -> rquickjs::Result<Promise<'js>> {
    let (promise, _, reject) = ctx.promise()?;
    match refused {
        rquickjs::Error::Exception => reject.call::<_, ()>((ctx.catch(),))?,
        e => return Err(e),
    }
    Ok(promise)
}

/// One tool call, made for the script: checked, counted, handed to the
/// async side, and answered later through its promise.
fn invoke<'js>(
    ctx: &Ctx<'js>,
    host: &Host,
    inflight: &Inflight<'js>,
    name: &str,
    args: Option<Value<'js>>,
) -> rquickjs::Result<Promise<'js>> {
    if !host.callable.iter().any(|(n, _)| n == name) {
        return rejected(ctx, unknown(ctx, host, name));
    }
    if inflight.started() >= host.calls as u64 {
        return rejected(ctx, bridge::throw(ctx, &format!("ctx.tools.call: at most {} calls per run", host.calls)));
    }
    let args = match args.map(|v| bridge::to_json(ctx, v)) {
        Some(Ok(json)) => json.unwrap_or_else(|| "{}".into()),
        Some(Err(e)) => return rejected(ctx, e),
        None => "{}".into(),
    };
    let (id, promise) = inflight.start(ctx, name)?;
    if host.asks.send(Ask { id, name: name.to_string(), args }).is_err() {
        inflight.settle(ctx, id, Err(("session_gone".into(), "the session is gone".into())))?;
    }
    Ok(promise)
}

fn unknown(ctx: &Ctx<'_>, host: &Host, name: &str) -> rquickjs::Error {
    let names: Vec<&str> = host.callable.iter().map(|(n, _)| n.as_str()).collect();
    bridge::throw(ctx, &format!("ctx.tools: no tool {name:?} to call; the tools are {names:?}"))
}
