//! A script's tool calls in flight (#267, ADR 0080): the promise each
//! `ctx.tools` call returned, and the loop that runs the script until its
//! own promise settles.
//!
//! The design choice: no host futures inside QuickJS. A call hands its
//! request to the async side and returns a pending promise at once; `drive`
//! runs QuickJS's job queue, and only when the script has nothing left to
//! do does it wait, off the script's clock, for the next answer and settle
//! that call's promise. So calls a script starts before awaiting them run
//! at the same time (as the async side allows, `host.rs`), and a script
//! that returns without awaiting one still returns. The resolvers are
//! QuickJS values held from Rust, out of the garbage collector's sight:
//! `Clear` drops them before the runtime goes, on every path.

use crate::bridge::Member;
use crate::sandbox::Clock;
use rquickjs::{Ctx, Exception, Function, Promise, Value};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use tokio::sync::mpsc;

/// What a tool call came back with: what the program gets, or its error's
/// code and message.
pub(crate) type Answer = Result<Got, (String, String)>;

/// What a program gets from a call that did not fail: the tool's text, or
/// the value it declares (`Tool::returns`, ADR 0080).
pub(crate) enum Got {
    Text(String),
    Value(serde_json::Value),
}
/// The code a shell call fails with when its command exits non-zero: not an
/// error to the program, which gets the output with its `[exit N]` line.
const EXIT: &str = "exit";

/// The calls a script has started and not yet seen answered.
pub(crate) struct Inflight<'js> {
    pending: RefCell<HashMap<u64, Resolvers<'js>>>,
    started: Cell<u64>,
}

struct Resolvers<'js> {
    tool: String,
    resolve: Function<'js>,
    reject: Function<'js>,
}

impl<'js> Inflight<'js> {
    pub(crate) fn new() -> Self {
        Self { pending: RefCell::default(), started: Cell::new(0) }
    }

    /// How many calls this run has started.
    pub(crate) fn started(&self) -> u64 {
        self.started.get()
    }

    /// A new call to `tool`: its id (from 1, in the order the script made
    /// them) and the promise its answer settles.
    pub(crate) fn start(&self, ctx: &Ctx<'js>, tool: &str) -> rquickjs::Result<(u64, Promise<'js>)> {
        let (promise, resolve, reject) = ctx.promise()?;
        let id = self.started.get() + 1;
        self.started.set(id);
        self.pending.borrow_mut().insert(id, Resolvers { tool: tool.into(), resolve, reject });
        Ok((id, promise))
    }

    /// Settle call `id` with its answer: its text, or a `ToolCallError`.
    pub(crate) fn settle(&self, ctx: &Ctx<'js>, id: u64, answer: Answer) -> rquickjs::Result<()> {
        let Some(r) = self.pending.borrow_mut().remove(&id) else { return Ok(()) };
        match answer {
            Ok(Got::Text(text)) => r.resolve.call((text,)),
            Ok(Got::Value(v)) => r.resolve.call((ctx.json_parse(v.to_string())?,)),
            Err((code, text)) if code == EXIT => r.resolve.call((text,)),
            Err((code, text)) => r.reject.call((tool_error(ctx, &r.tool, &code, &text)?,)),
        }
    }

    fn waiting(&self) -> bool {
        !self.pending.borrow().is_empty()
    }

    /// A guard that drops every resolver when it goes, so nothing the
    /// script left unanswered outlives its runtime.
    pub(crate) fn clear_on_drop(&self) -> Clear<'_, 'js> {
        Clear(self)
    }
}

pub(crate) struct Clear<'a, 'js>(&'a Inflight<'js>);

impl Drop for Clear<'_, '_> {
    fn drop(&mut self) {
        self.0.pending.borrow_mut().clear();
    }
}

/// Run the script until `value` (what its entry point returned) settles:
/// pending jobs first, and when there are none, the next answer, waited for
/// off `clock`. A promise still pending with nothing in flight never will
/// settle, which is an error.
pub(crate) fn drive<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
    inflight: &Inflight<'js>,
    answers: &RefCell<mpsc::UnboundedReceiver<(u64, Answer)>>,
    clock: &Clock,
) -> rquickjs::Result<Value<'js>> {
    let Some(promise) = value.as_promise().cloned() else { return Ok(value) };
    loop {
        if let Some(settled) = promise.result::<Value>() {
            return settled;
        }
        if let Err(err) = ctx.drain_jobs() {
            let value = err.into_value(ctx)?;
            return Err(ctx.throw(value));
        }
        if let Some(settled) = promise.result::<Value>() {
            return settled;
        }
        if !inflight.waiting() {
            return Err(rquickjs::Error::WouldBlock);
        }
        match clock.hold(|| answers.borrow_mut().blocking_recv()) {
            Some((id, answer)) => inflight.settle(ctx, id, answer)?,
            None => return Err(crate::bridge::throw(ctx, "ctx.tools: the session stopped the calls")),
        }
    }
}

/// Properties set on `ToolCallError`, bound by `tool_error` and rendered by
/// `docs` (#584).
pub(crate) const TOOL_CALL_ERROR_MEMBERS: &[Member] = &[
    Member { name: "name", signature: "name: \"ToolCallError\"", doc: "Always `\"ToolCallError\"`." },
    Member { name: "message", signature: "message: string", doc: "Error detail prefixed with the tool name." },
    Member { name: "code", signature: "code: string", doc: "Machine-readable tool error code." },
    Member { name: "tool", signature: "tool: string", doc: "Name of the tool that failed." },
];

/// A `ToolCallError`: `name`, `code`, `tool` and a message that starts with
/// the tool's name.
pub(crate) fn tool_error<'js>(ctx: &Ctx<'js>, tool: &str, code: &str, text: &str) -> rquickjs::Result<Value<'js>> {
    let e = Exception::from_message(ctx.clone(), &format!("{tool}: {text}"))?;
    let o = e.as_object();
    o.set(TOOL_CALL_ERROR_MEMBERS[0].name, "ToolCallError")?;
    o.set(TOOL_CALL_ERROR_MEMBERS[2].name, code)?;
    o.set(TOOL_CALL_ERROR_MEMBERS[3].name, tool)?;
    Ok(e.into_value())
}
