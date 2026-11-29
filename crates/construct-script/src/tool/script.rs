//! One tool script as a `Tool`: its definition from `meta`, and a call that
//! runs `run(args, ctx)` on a thread of its own while this task serves the
//! tools it asks for.
//!
//! The design choice: what a script may call is fixed when its call starts
//! (the catalog's tools, minus scripts and `enable_tools`), each child call
//! runs through `Catalog::call_with` under the model's call (`Call::child`)
//! and is journaled as `Event::ChildTool`, and a cancelled turn stops the
//! script at its next instruction. State commits only on a clean return.

use super::bridge::{self, Ask, Host};
use super::{Origin, StoreCell};
use crate::bridge::Call as Bridged;
use crate::sandbox::{self, Clock, Compiled, Limits};
use crate::state::Txn;
use construct_core::event::Event;
use construct_core::event::payload::ChildTool;
use construct_core::tools::{Call, Catalog, Ctx, ENABLE_TOOLS, Group, Output, Tool, ToolError, def};
use serde_json::Value;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::mpsc;

/// The most of a child call's output its journal row keeps, in bytes.
const ROW_OUTPUT_MAX: usize = 2 << 10;

#[derive(Clone)]
pub(crate) struct ScriptTool {
    name: String,
    /// Where it came from, in errors and logs (`tools/<name>.js`).
    label: String,
    /// Its `ctx.state` namespace in the shared store.
    key: String,
    description: String,
    schema: Value,
    compiled: Compiled,
    limits: Limits,
    store: Arc<StoreCell>,
}

impl ScriptTool {
    pub(crate) fn new(origin: &Origin, description: &str, schema: Value, compiled: Compiled, limits: Limits) -> Self {
        Self {
            name: origin.name.clone(),
            label: origin.label.clone(),
            key: origin.key.clone(),
            description: description.into(),
            schema,
            compiled,
            limits,
            store: origin.store.clone(),
        }
    }

    /// What `ctx.tools` offers: every tool but scripts and `enable_tools`.
    fn callable(catalog: Option<&Catalog>) -> Vec<(String, Value)> {
        let Some(c) = catalog else { return Vec::new() };
        c.names()
            .into_iter()
            .filter(|n| n != ENABLE_TOOLS && c.group_of(n) != Some(Group::Scripts))
            .filter_map(|n| c.get(&n).map(|t| (n, t.definition())))
            .collect()
    }

    /// The script's own run, on a blocking thread: the text it returns.
    fn run(&self, args: String, host: Host) -> Result<String, String> {
        let txn = self.store.get().map(|s| Txn::new(s, &self.key));
        let call = Bridged::new(txn, self.limits.output);
        let clock = host.clock.clone();
        let host = Rc::new(host);
        let out = sandbox::run_clocked(&self.compiled, &self.limits, &clock, |ctx, ns| {
            let run: rquickjs::Function = ns.get("run")?;
            let a = ctx.json_parse(args)?;
            let c = bridge::tool_ctx(ctx, &call, host.clone())?;
            let v = sandbox::settle(run.call((a, c))?)?;
            if let Some(s) = v.as_string() {
                return s.to_string();
            }
            Ok(crate::bridge::to_json(ctx, v)?.unwrap_or_default())
        })?;
        drop(host);
        let call = Rc::try_unwrap(call).map_err(|_| "the script kept its ctx".to_string())?.into_inner();
        for line in &call.logs {
            eprintln!("construct: script {}: {line}", self.label);
        }
        if let Ok(txn) = call.state {
            txn.commit()?;
        }
        if out.len() > self.limits.output {
            return Err(format!("returned {} bytes, over the {}-byte limit", out.len(), self.limits.output));
        }
        Ok(out)
    }
}

#[async_trait::async_trait]
impl Tool for ScriptTool {
    fn name(&self) -> &str {
        &self.name
    }
    fn group(&self) -> Group {
        Group::Scripts
    }
    fn definition(&self) -> Value {
        def(&self.name, &self.description, self.schema.clone())
    }
    async fn call(&self, ctx: &Ctx, args: Value) -> Result<Output, ToolError> {
        self.call_with(ctx, &Call::detached(""), args).await
    }
    async fn call_with(&self, ctx: &Ctx, call: &Call, args: Value) -> Result<Output, ToolError> {
        let catalog = call.catalog();
        let (asks, mut asked) = mpsc::unbounded_channel::<Ask>();
        let clock = Arc::new(Clock::default());
        let host = Host { asks, callable: Self::callable(catalog.as_deref()), clock: clock.clone() };
        let me = self.clone();
        let mut done = tokio::task::spawn_blocking(move || me.run(args.to_string(), host));
        let mut cancel = ctx.cancel_signal();
        let mut watching = true;
        let mut n = 0u32;
        let result = loop {
            tokio::select! {
                r = &mut done => break r.unwrap_or_else(|e| Err(format!("the script crashed: {e}"))),
                Some(ask) = asked.recv() => {
                    n += 1;
                    let answer = match &catalog {
                        Some(c) => child(c, ctx, call, n, &ask).await,
                        None => Err("this call has no session to run tools in".into()),
                    };
                    let _ = ask.reply.send(answer);
                }
                changed = cancel.changed(), if watching => match changed {
                    Ok(()) if *cancel.borrow() => clock.stop(),
                    Ok(()) => {}
                    Err(_) => watching = false,
                },
            }
        };
        let text = result.map_err(|e| ToolError::new("script_failed", format!("{}: {e}", self.label)))?;
        Ok(Output::plain(ctx.cap_output(&self.name, &text)))
    }
}

/// Run one `ctx.tools.call` under the model's call, and journal it.
async fn child(catalog: &Catalog, ctx: &Ctx, call: &Call, n: u32, ask: &Ask) -> Result<String, String> {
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
        code,
    }));
    if ok { Ok(text) } else { Err(text) }
}
