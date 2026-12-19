//! One tool script as a `Tool`: its definition from `meta`, and a call that
//! runs `run(args, ctx)` on a thread of its own while `host::serve` runs the
//! tools it asks for.
//!
//! The design choice: state commits only on a clean return; tool calls act
//! at once (`tool/bridge.rs`).

use super::bridge::{self, Host};
use super::inflight::{self, Inflight};
use super::learned as learned_tool;
use super::{Origin, PARALLEL_MAX, StoreCell, host};
use crate::bridge::Call as Bridged;
use crate::sandbox::{self, Compiled, Limits};
use crate::state::Txn;
use construct_core::event::Event;
use construct_core::tools::{Call, Ctx, Group, Output, Tool, ToolError, def};
use serde_json::{Value, json};
use std::rc::Rc;
use std::sync::Arc;

/// The longest tool name: the provider's limit.
const NAME_MAX: usize = 64;

/// Whether `name` can name a tool: letters, digits, `_` or `-`, at most
/// the provider's limit.
pub(crate) fn plain(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= NAME_MAX
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Compile and dry-run a tool script: a plain name, an exported `run`, and
/// `meta.description`; `meta.schema` defaults to an object with no fields.
pub(super) fn load(origin: &Origin, source: &str, limits: &Limits, calls: usize) -> Result<ScriptTool, String> {
    let name = origin.name.as_str();
    if !plain(name) {
        return Err(format!("the file name must be a tool name: letters, digits, _ or -, at most {NAME_MAX}"));
    }
    let compiled = sandbox::compile(&origin.label, source)?;
    let meta = sandbox::run(&compiled, limits, |ctx, ns| {
        let run: rquickjs::Value = ns.get("run")?;
        if !run.is_function() {
            return Err(rquickjs::Exception::throw_message(ctx, "must export a function run(args, ctx)"));
        }
        let meta: rquickjs::Value = ns.get("meta")?;
        ctx.json_stringify(meta)?.map(|s| s.to_string()).transpose()
    })?;
    let meta: Value = meta.as_deref().and_then(|m| serde_json::from_str(m).ok()).unwrap_or(Value::Null);
    if let Some(n) = meta.get("name").and_then(Value::as_str)
        && n != name
    {
        return Err(format!("meta.name is {n:?}, but a tool script is named by its file ({name:?})"));
    }
    let description = meta.get("description").and_then(Value::as_str).map(str::trim).unwrap_or_default();
    if description.is_empty() {
        return Err("must export const meta = { description: \"...\", schema: { ... } }".into());
    }
    let schema = match meta.get("schema") {
        None | Some(Value::Null) => json!({ "type": "object", "properties": {} }),
        Some(s) if s.get("type").and_then(Value::as_str) == Some("object") => s.clone(),
        Some(_) => return Err("meta.schema must be a JSON schema with type \"object\"".into()),
    };
    Ok(ScriptTool::new(origin, description, schema, compiled, *limits, calls))
}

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
    /// A learner-proposed tool's consecutive-failure counter (#186).
    learned: Option<Arc<learned_tool::Learned>>,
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
            learned: origin.learned.clone().map(|p| learned_tool::Learned::open(&origin.name, p)),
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
        if self.learned.is_some() { Group::Core } else { Group::Scripts }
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
        let ok = result.is_ok();
        let error = result.as_ref().err().cloned();
        if let Some(retired) = self.learned.as_ref().and_then(|l| l.record(ok, error.as_deref())) {
            call.emit(Event::Note {
                class: "script".into(),
                kind: "learned_retired".into(),
                detail: retired,
                count: 1,
            });
        }
        let text = result.map_err(|e| ToolError::new("script_failed", format!("{}: {e}", self.label)))?;
        Ok(Output::plain(ctx.cap_output(&self.name, &text)))
    }
}
