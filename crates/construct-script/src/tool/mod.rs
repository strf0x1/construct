//! Tool scripts: the operator's JS tools in `$CONSTRUCT_HOME/scripts/tools/`
//! (ADR 0079, #417). A script is one routed tool, named by its file:
//!
//! ```js
//! export const meta = {
//!   description: "Count the TODOs under a path",
//!   schema: { type: "object", properties: { path: { type: "string" } }, required: ["path"] },
//! };
//! export async function run(args, ctx) {
//!   const out = ctx.tools.call("grep", { pattern: "TODO", path: args.path });
//!   return `${out.split("\n").filter(Boolean).length} TODOs`;
//! }
//! ```
//!
//! The design choices: scripts reload only at a turn's start (`LiveTools`),
//! keeping the last version that loaded; a script calls the session's other
//! tools through `ctx.tools`, never another script or `enable_tools`; and
//! only the operator's home is read. A project's `.construct/scripts/` and
//! anything the agent writes wait for the approval flow (#417's trust tiers).

mod bridge;
mod script;

pub use bridge::CALLS_MAX;

use crate::reload::{Change, Library};
use crate::sandbox::{self, Limits};
use crate::state::Store;
use construct_core::config::{Paths, ToolsConfig};
use construct_core::jobs::Jobs;
use construct_core::tools::live::{LiveTools, Note, Refreshed};
use construct_core::tools::{Deck, Tool, ToolSource};
use script::ScriptTool;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The `class` of the notes tool scripts leave, and their kind.
pub const NOTE_CLASS: &str = "script";
pub const RELOAD_FAILED: &str = "reload_failed";
/// The longest tool name: the provider's limit.
const NAME_MAX: usize = 64;

/// What one run of a tool script may use: more time and output than a wake
/// filter, since a tool's answer goes to the model.
pub fn limits() -> Limits {
    Limits { memory: 32 << 20, timeout: Duration::from_secs(5), output: 64 << 10 }
}

/// The `ToolSource` the binary's `script` feature registers. One per
/// process; every session's catalog gets its own view of it.
#[derive(Clone)]
pub struct ToolScripts {
    inner: Arc<Mutex<Inner>>,
}

struct Inner {
    library: Library<ScriptTool>,
    /// Bumped whenever the live set changes, so each view knows it is behind.
    generation: u64,
    limits: Limits,
    store: Arc<StoreCell>,
}

/// The state store, opened on first use and shared by every script.
pub(crate) struct StoreCell {
    file: PathBuf,
    open: Mutex<Option<Arc<Store>>>,
}

impl StoreCell {
    pub(crate) fn get(&self) -> Result<Arc<Store>, String> {
        let mut g = self.open.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = &*g {
            return Ok(s.clone());
        }
        let s = Store::open(&self.file)?;
        *g = Some(s.clone());
        Ok(s)
    }
}

impl ToolScripts {
    /// Scripts under this home's `scripts/tools/`, state in `scripts/state.sqlite`.
    pub fn for_home(paths: &Paths) -> Self {
        let root = paths.home.join("scripts");
        Self::new(root.join("tools"), root.join("state.sqlite"), limits())
    }

    pub fn new(dir: PathBuf, state_file: PathBuf, limits: Limits) -> Self {
        let store = Arc::new(StoreCell { file: state_file, open: Mutex::new(None) });
        let inner = Inner { library: Library::new(dir), generation: 0, limits, store };
        Self { inner: Arc::new(Mutex::new(inner)) }
    }
}

impl ToolSource for ToolScripts {
    fn tools(&self, _cfg: &ToolsConfig, _deck: &Deck, _jobs: &Jobs) -> anyhow::Result<Vec<Arc<dyn Tool>>> {
        Ok(Vec::new())
    }

    fn live(&self, _cfg: &ToolsConfig) -> Option<Arc<dyn LiveTools>> {
        Some(Arc::new(View { scripts: self.clone(), seen: Mutex::new(None) }))
    }
}

/// One catalog's view: the generation it last took the tools at.
struct View {
    scripts: ToolScripts,
    seen: Mutex<Option<u64>>,
}

impl LiveTools for View {
    fn refresh(&self) -> Refreshed {
        let mut g = self.scripts.inner.lock().unwrap_or_else(|e| e.into_inner());
        let (limits, store) = (g.limits, g.store.clone());
        let changes = g.library.refresh(|name, src| load(name, src, &limits, &store));
        let mut notes = Vec::new();
        for change in changes {
            match change {
                Change::Loaded { name } => {
                    g.generation += 1;
                    status(&format!("loaded tools/{name}.js"));
                }
                Change::Removed { name } => {
                    g.generation += 1;
                    status(&format!("removed tools/{name}.js"));
                }
                Change::Failed { name, error, kept } => {
                    let tail = if kept { "keeping the previous version" } else { "not loaded" };
                    let detail = crate::bridge::cap(&format!("tools/{name}.js: {error}; {tail}"), 300);
                    status(&detail);
                    notes.push(Note { class: NOTE_CLASS.into(), kind: RELOAD_FAILED.into(), detail });
                }
            }
        }
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        if *seen == Some(g.generation) {
            return Refreshed { tools: None, notes };
        }
        *seen = Some(g.generation);
        let tools = g.library.iter().map(|(_, t)| -> Arc<dyn Tool> { Arc::new(t.as_ref().clone()) }).collect();
        Refreshed { tools: Some(tools), notes }
    }
}

/// Compile and dry-run a tool script: a plain name, an exported `run`, and
/// `meta.description`; `meta.schema` defaults to an object with no fields.
fn load(name: &str, source: &str, limits: &Limits, store: &Arc<StoreCell>) -> Result<ScriptTool, String> {
    let plain = !name.is_empty()
        && name.len() <= NAME_MAX
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if !plain {
        return Err(format!("the file name must be a tool name: letters, digits, _ or -, at most {NAME_MAX}"));
    }
    let compiled = sandbox::compile(&format!("tools/{name}.js"), source)?;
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
    Ok(ScriptTool::new(name, description, schema, compiled, *limits, store.clone()))
}

fn status(line: &str) {
    eprintln!("construct: script {line}");
}
