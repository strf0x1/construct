//! `ctx` for a tool script: `ctx.tools` beside the shared `state` and `log`.
//!
//! The design choice: the script runs on its own thread and never holds the
//! session. `ctx.tools.call` hands the request to the async side that does
//! (`Ask`), and waits for the answer off the script's clock, so the tool runs
//! with the session's own permissions, sandbox and journal, and a long shell
//! call does not count against the script's time limit. Unlike `ctx.wake`,
//! a tool call acts at once: a script that throws after one has still run it.
//!
//! What a call gives back is the same for every role: a promise of the
//! tool's text, or one rejected with a `ToolCallError` carrying `code`,
//! `tool` and the message. The call itself has already run when the promise
//! is made: calls run one at a time, in the order the script makes them. A command
//! that ran and exited non-zero is not an error to the program: its output
//! comes back with its `[exit N]` line, so a failing test run does not
//! abort the program that ran it. Each tool is also a method,
//! `ctx.tools.read({ path })`, the form models write unprompted.

use crate::bridge::{self, Call};
use crate::sandbox::Clock;
use rquickjs::function::Opt;
use rquickjs::{Ctx, Exception, Function, Object, Promise, Value};
use serde_json::Value as Json;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

/// The most tools one run of a tool script may call.
pub const CALLS_MAX: usize = 32;
/// The code a shell call fails with when its command exits non-zero.
const EXIT: &str = "exit";
/// What `ctx.tools` itself answers to, so no tool's method can hide them.
const OWN: [&str; 3] = ["list", "describe", "call"];

/// One `ctx.tools.call` for the async side to run.
pub struct Ask {
    pub name: String,
    pub args: String,
    /// The tool's text, or its error's code and message.
    pub reply: oneshot::Sender<Result<String, (String, String)>>,
}

/// What `ctx.tools` reaches: the tools a script may call (name and
/// definition), and the way to ask for one.
pub struct Host {
    pub asks: mpsc::UnboundedSender<Ask>,
    pub callable: Vec<(String, Json)>,
    pub clock: Arc<Clock>,
    /// The most tools one run may call.
    pub calls: usize,
}

/// `ctx` for a tool script.
pub fn tool_ctx<'js>(ctx: &Ctx<'js>, call: &Rc<RefCell<Call>>, host: Rc<Host>) -> rquickjs::Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    obj.set("state", bridge::state_obj(ctx, call)?)?;
    obj.set("log", bridge::log_fn(ctx, call)?)?;
    obj.set("tools", tools_obj(ctx, host)?)?;
    Ok(obj)
}

/// `ctx.tools`: `list`, `describe`, `call`, and each tool as a method.
pub(crate) fn tools_obj<'js>(ctx: &Ctx<'js>, host: Rc<Host>) -> rquickjs::Result<Object<'js>> {
    let tools = Object::new(ctx.clone())?;
    let h = host.clone();
    let list = Function::new(ctx.clone(), move |ctx: Ctx<'js>| -> rquickjs::Result<Value<'js>> {
        let names: Vec<&str> = h.callable.iter().map(|(n, _)| n.as_str()).collect();
        ctx.json_parse(serde_json::to_string(&names).unwrap_or_else(|_| "[]".into()))
    })?;
    tools.set("list", list)?;

    let h = host.clone();
    let describe = Function::new(ctx.clone(), move |ctx: Ctx<'js>, name: String| -> rquickjs::Result<Value<'js>> {
        match h.callable.iter().find(|(n, _)| *n == name) {
            Some((_, def)) => ctx.json_parse(def.to_string()),
            None => Err(unknown(&ctx, &h, &name)),
        }
    })?;
    tools.set("describe", describe)?;

    let calls = Rc::new(Cell::new(0usize));
    let call = {
        let (host, calls) = (host.clone(), calls.clone());
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, name: String, args: Opt<Value<'js>>| -> rquickjs::Result<Promise<'js>> {
                promised(&ctx, invoke(&ctx, &host, &calls, &name, args.0))
            },
        )?
    };
    tools.set("call", call)?;
    for (name, _) in host.callable.iter().filter(|(n, _)| !OWN.contains(&n.as_str())) {
        let (host, calls, tool) = (host.clone(), calls.clone(), name.clone());
        let method = Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Opt<Value<'js>>| {
            promised(&ctx, invoke(&ctx, &host, &calls, &tool, args.0))
        })?;
        tools.set(name.as_str(), method)?;
    }
    Ok(tools)
}

/// A call's outcome as a settled promise, so a failure rejects (and
/// `Promise.allSettled` sees it) instead of throwing where it was called.
fn promised<'js>(ctx: &Ctx<'js>, outcome: rquickjs::Result<String>) -> rquickjs::Result<Promise<'js>> {
    let (promise, resolve, reject) = ctx.promise()?;
    match outcome {
        Ok(text) => resolve.call::<_, ()>((text,))?,
        Err(rquickjs::Error::Exception) => reject.call::<_, ()>((ctx.catch(),))?,
        Err(e) => return Err(e),
    }
    Ok(promise)
}

/// One tool call, made for the script: counted, handed to the async side,
/// and waited for off the script's clock.
fn invoke<'js>(
    ctx: &Ctx<'js>,
    host: &Host,
    calls: &Cell<usize>,
    name: &str,
    args: Option<Value<'js>>,
) -> rquickjs::Result<String> {
    if !host.callable.iter().any(|(n, _)| n == name) {
        return Err(unknown(ctx, host, name));
    }
    if calls.get() >= host.calls {
        return Err(bridge::throw(ctx, &format!("ctx.tools.call: at most {} calls per run", host.calls)));
    }
    calls.set(calls.get() + 1);
    let args = match args {
        Some(v) => bridge::to_json(ctx, v)?.unwrap_or_else(|| "{}".into()),
        None => "{}".into(),
    };
    let (reply, answer) = oneshot::channel();
    if host.asks.send(Ask { name: name.to_string(), args, reply }).is_err() {
        return Err(bridge::throw(ctx, "ctx.tools.call: the session is gone"));
    }
    match host.clock.hold(|| answer.blocking_recv()) {
        Ok(Ok(text)) => Ok(text),
        Ok(Err((code, text))) if code == EXIT => Ok(text),
        Ok(Err((code, text))) => Err(tool_error(ctx, name, &code, &text)),
        Err(_) => Err(bridge::throw(ctx, "ctx.tools.call: the session stopped the call")),
    }
}

/// A thrown `ToolCallError`: `name`, `code`, `tool` and a message that
/// starts with the tool's name.
fn tool_error(ctx: &Ctx<'_>, tool: &str, code: &str, text: &str) -> rquickjs::Error {
    let message = format!("{tool}: {text}");
    let built = (|| {
        let e = Exception::from_message(ctx.clone(), &message)?;
        let o = e.as_object();
        o.set("name", "ToolCallError")?;
        o.set("code", code)?;
        o.set("tool", tool)?;
        Ok::<_, rquickjs::Error>(e.throw())
    })();
    built.unwrap_or_else(|e| e)
}

fn unknown(ctx: &Ctx<'_>, host: &Host, name: &str) -> rquickjs::Error {
    let names: Vec<&str> = host.callable.iter().map(|(n, _)| n.as_str()).collect();
    bridge::throw(ctx, &format!("ctx.tools: no tool {name:?} to call; the tools are {names:?}"))
}
