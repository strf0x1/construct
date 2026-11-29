//! `ctx` for a tool script: `ctx.tools` beside the shared `state` and `log`.
//!
//! The design choice: the script runs on its own thread and never holds the
//! session. `ctx.tools.call` hands the request to the async side that does
//! (`Ask`), and waits for the answer off the script's clock, so the tool runs
//! with the session's own permissions, sandbox and journal, and a long shell
//! call does not count against the script's time limit. Unlike `ctx.wake`,
//! a tool call acts at once: a script that throws after one has still run it.

use crate::bridge::{self, Call};
use crate::sandbox::Clock;
use rquickjs::{Ctx, Exception, Function, Object, Value};
use serde_json::Value as Json;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};

/// The most tools one run of a script may call.
pub const CALLS_MAX: usize = 32;

/// One `ctx.tools.call` for the async side to run.
pub struct Ask {
    pub name: String,
    pub args: String,
    pub reply: oneshot::Sender<Result<String, String>>,
}

/// What `ctx.tools` reaches: the tools a script may call (name and
/// definition), and the way to ask for one.
pub struct Host {
    pub asks: mpsc::UnboundedSender<Ask>,
    pub callable: Vec<(String, Json)>,
    pub clock: Arc<Clock>,
}

/// `ctx` for a tool script.
pub fn tool_ctx<'js>(ctx: &Ctx<'js>, call: &Rc<RefCell<Call>>, host: Rc<Host>) -> rquickjs::Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    obj.set("state", bridge::state_obj(ctx, call)?)?;
    obj.set("log", bridge::log_fn(ctx, call)?)?;
    obj.set("tools", tools_obj(ctx, host)?)?;
    Ok(obj)
}

fn tools_obj<'js>(ctx: &Ctx<'js>, host: Rc<Host>) -> rquickjs::Result<Object<'js>> {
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
    let call = Function::new(
        ctx.clone(),
        move |ctx: Ctx<'js>, name: String, args: rquickjs::function::Opt<Value<'js>>| -> rquickjs::Result<String> {
            if !host.callable.iter().any(|(n, _)| *n == name) {
                return Err(unknown(&ctx, &host, &name));
            }
            if calls.get() >= CALLS_MAX {
                return Err(bridge::throw(&ctx, &format!("ctx.tools.call: at most {CALLS_MAX} calls per run")));
            }
            calls.set(calls.get() + 1);
            let args = match args.0 {
                Some(v) => bridge::to_json(&ctx, v)?.unwrap_or_else(|| "{}".into()),
                None => "{}".into(),
            };
            let (reply, answer) = oneshot::channel();
            if host.asks.send(Ask { name: name.clone(), args, reply }).is_err() {
                return Err(bridge::throw(&ctx, "ctx.tools.call: the session is gone"));
            }
            match host.clock.hold(|| answer.blocking_recv()) {
                Ok(Ok(text)) => Ok(text),
                Ok(Err(e)) => Err(Exception::throw_message(&ctx, &format!("{name}: {e}"))),
                Err(_) => Err(bridge::throw(&ctx, "ctx.tools.call: the session stopped the call")),
            }
        },
    )?;
    tools.set("call", call)?;
    Ok(tools)
}

fn unknown(ctx: &Ctx<'_>, host: &Host, name: &str) -> rquickjs::Error {
    let names: Vec<&str> = host.callable.iter().map(|(n, _)| n.as_str()).collect();
    bridge::throw(ctx, &format!("ctx.tools: no tool {name:?} to call; the tools are {names:?}"))
}
