//! One tool script as a `Tool`: its definition from `meta`, and a call that
//! runs `run(args, ctx)` on a thread of its own while `host::serve` runs the
//! tools it asks for.
//!
//! The design choice: state commits only on a clean return; tool calls act
//! at once (`tool/bridge.rs`).

use super::bridge::{self, Host};
use super::inflight::{self, Inflight};
use super::{Origin, PARALLEL_MAX, StoreCell, host};
use crate::bridge::Call as Bridged;
use crate::sandbox::{self, Compiled, Limits};
use crate::state::Txn;
use construct_core::tools::{Call, Ctx, Group, Output, Tool, ToolError, def};
use serde_json::Value;
use std::rc::Rc;
use std::sync::Arc;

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
    /// The most tool calls this script may make on one run (`[script.tools]`).
    calls: usize,
    store: Arc<StoreCell>,
}

impl ScriptTool {
    pub(crate) fn new(
        origin: &Origin,
        description: &str,
        schema: Value,
        compiled: Compiled,
        limits: Limits,
        calls: usize,
    ) -> Self {
        Self {
            name: origin.name.clone(),
            label: origin.label.clone(),
            key: origin.key.clone(),
            description: description.into(),
            schema,
            compiled,
            limits,
            calls,
            store: origin.store.clone(),
        }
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
            let inflight = Rc::new(Inflight::new());
            let _clear = inflight.clear_on_drop();
            let c = bridge::tool_ctx(ctx, &call, host.clone(), &inflight)?;
            let v = inflight::drive(ctx, run.call((a, c))?, &inflight, &host.answers, &host.clock)?;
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
        let me = self.clone();
        let result =
            host::serve(ctx, call, &self.name, me.calls, PARALLEL_MAX, move |h| me.run(args.to_string(), h)).await;
        let text = result.map_err(|e| ToolError::new("script_failed", format!("{}: {e}", self.label)))?;
        Ok(Output::plain(ctx.cap_output(&self.name, &text)))
    }
}
