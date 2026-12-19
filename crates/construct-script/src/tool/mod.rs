//! Tool scripts: the operator's JS tools in `$CONSTRUCT_HOME/scripts/tools/`
//! (ADR 0079, #417). A script is one routed tool, named by its file:
//!
//! ```js
//! export const meta = {
//!   description: "Count the TODOs under a path",
//!   schema: { type: "object", properties: { path: { type: "string" } }, required: ["path"] },
//! };
//! export async function run(args, ctx) {
//!   const out = await ctx.tools.call("grep", { pattern: "TODO", path: args.path });
//!   return `${out.split("\n").filter(Boolean).length} TODOs`;
//! }
//! ```
//!
//! The design choices: scripts reload only at a turn's start (`LiveTools`),
//! keeping the last version that loaded; a script calls the session's other
//! tools through `ctx.tools`, never another script or `enable_tools`; and
//! only construct's home is read. A project's own scripts
//! (`.construct/scripts/tools/`, which the agent can write) run only as the
//! copy a person approved into the project's kit (`propose`, the `script`
//! tool), and an operator script of the same name wins.

mod bridge;
mod code;
mod host;
mod inflight;
mod push;
mod readonly;
mod script;
mod signature;

pub(crate) use bridge::{Host, tools_obj};
pub use host::PARALLEL_MAX;
use host::serve_on;
pub(crate) use inflight::{Inflight, drive};
pub use readonly::WakeTools;

use crate::reload::{Change, Library};
use crate::sandbox::Limits;
use crate::state::Store;
use construct_core::config::{Paths, ScriptConfig, ToolsConfig};
use construct_core::tools::Tool;
use construct_core::tools::live::{LiveTools, Note, Refreshed};
pub(crate) use script::plain;
use script::{ScriptTool, load};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The `class` of the notes tool scripts leave, and their kind.
pub const NOTE_CLASS: &str = "script";
pub const RELOAD_FAILED: &str = "reload_failed";

/// What one run of a tool script may use: more time and output than a wake
/// filter, since a tool's answer goes to the model. The fallback when a
/// `[script.tools]` value cannot be read; `Config::load` rejects those
/// (#436), so this only serves a hand-built config.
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
    /// The operator's, in `$CONSTRUCT_HOME/scripts/tools/`.
    library: Library<ScriptTool>,
    /// Each project's approved copies, by kit (`approved_dir`).
    projects: BTreeMap<PathBuf, Library<ScriptTool>>,
    /// Bumped whenever the live set changes, so each view knows it is behind.
    generation: u64,
    limits: Limits,
    /// The most tool calls one script may make on one run (`[script.tools]`).
    calls: usize,
    /// The `[script]` table: the code mode program's ceilings and the wake
    /// role's, for a proposal's wake dry-run (#436).
    script: ScriptConfig,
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
    /// Scripts under this home's `scripts/tools/`, state in
    /// `scripts/state.sqlite`, under the `[script]` ceilings (#436).
    pub fn for_home(paths: &Paths, script: &ScriptConfig) -> Self {
        let root = paths.home.join("scripts");
        let limits = Limits::from_cfg(script.tools.memory_mb, &script.tools.timeout, script.tools.output_kb)
            .unwrap_or_else(|e| {
                status(&format!("script.tools: {e}; using the defaults"));
                limits()
            });
        Self::new(root.join("tools"), root.join("state.sqlite"), limits, script)
    }

    pub fn new(dir: PathBuf, state_file: PathBuf, limits: Limits, script: &ScriptConfig) -> Self {
        let store = Arc::new(StoreCell { file: state_file, open: Mutex::new(None) });
        let inner = Inner {
            library: Library::new(dir),
            projects: BTreeMap::new(),
            generation: 0,
            limits,
            calls: script.tools.calls,
            script: script.clone(),
            store,
        };
        Self { inner: Arc::new(Mutex::new(inner)) }
    }
}

/// Where a project's approved tool scripts live: in its kit, inside
/// construct's home, where the agent cannot write.
pub(crate) fn approved_dir(kit: &Path) -> PathBuf {
    kit.join("scripts").join("tools")
}

/// Who a script belongs to, which names its errors and its state.
pub(crate) struct Origin {
    name: String,
    label: String,
    key: String,
    store: Arc<StoreCell>,
}

impl Origin {
    fn operator(name: &str, store: &Arc<StoreCell>) -> Self {
        let (label, key) = (format!("tools/{name}.js"), format!("tools/{name}"));
        Self { name: name.into(), label, key, store: store.clone() }
    }

    /// A project's script, keyed by its kit so two projects' `ctx.state`
    /// never meet.
    pub(crate) fn project(name: &str, kit: &Path, store: &Arc<StoreCell>) -> Self {
        let id = kit.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let (label, key) = (format!(".construct/scripts/tools/{name}.js"), format!("project/{id}/tools/{name}"));
        Self { name: name.into(), label, key, store: store.clone() }
    }
}

impl ToolScripts {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Dry-run `source` as the project script `name` of `kit`, the check a
    /// proposal passes before anyone is asked.
    pub(crate) fn check_project(&self, name: &str, source: &str, kit: &Path) -> Result<(), String> {
        let g = self.lock();
        load(&Origin::project(name, kit, &g.store), source, &g.limits, g.calls).map(|_| ())
    }

    /// Whether the operator has a tool script called `name`, live or not.
    pub(crate) fn operator_has(&self, name: &str) -> bool {
        let g = self.lock();
        g.library.dir().join(format!("{name}.js")).exists() || g.library.is_live(name)
    }

    /// The operator's scripts as of the last refresh.
    pub(crate) fn operator_status(&self) -> Vec<crate::reload::Status> {
        self.lock().library.status()
    }

    /// The `[script]` config this source was built with.
    pub(crate) fn script_config(&self) -> ScriptConfig {
        self.lock().script.clone()
    }

    /// The `codemode` tool for `cfg`, when `[tools.codemode]` is enabled.
    pub(crate) fn codemode(&self, cfg: &ToolsConfig) -> anyhow::Result<Option<Arc<dyn Tool>>> {
        let script = self.lock().script.clone();
        match code::Mode::parse(&cfg.codemode.mode) {
            None => Ok(None),
            Some(Ok(mode)) => {
                let limits =
                    Limits::from_cfg(script.codemode.memory_mb, &script.codemode.timeout, script.codemode.output_kb)
                        .map_err(anyhow::Error::msg)?;
                Ok(Some(Arc::new(code::CodeMode::new(
                    limits,
                    script.codemode.calls,
                    script.codemode.parallel,
                    mode,
                    cfg,
                ))))
            }
            Some(Err(e)) => anyhow::bail!("[tools.codemode] mode: {e}"),
        }
    }

    /// A catalog's live view of this source, scoped to `kit` when in a project.
    pub(crate) fn live_view(&self, kit: Option<&Path>) -> Arc<dyn LiveTools> {
        Arc::new(View { scripts: self.clone(), kit: kit.map(Path::to_path_buf), seen: Mutex::new(None) })
    }
}

/// One catalog's view: its project's kit, and the generation it last took
/// the tools at.
struct View {
    scripts: ToolScripts,
    kit: Option<PathBuf>,
    seen: Mutex<Option<u64>>,
}

impl LiveTools for View {
    fn refresh(&self) -> Refreshed {
        let mut g = self.scripts.lock();
        let (limits, store, calls) = (g.limits, g.store.clone(), g.calls);
        let mut changes = g.library.refresh(|name, src| load(&Origin::operator(name, &store), src, &limits, calls));
        let label = |name: &str| format!("tools/{name}.js");
        let mut notes = report(&mut g.generation, changes.drain(..), label);
        if let Some(kit) = &self.kit {
            let lib = g.projects.entry(kit.clone()).or_insert_with(|| Library::new(approved_dir(kit)));
            let changes = lib.refresh(|name, src| load(&Origin::project(name, kit, &store), src, &limits, calls));
            let label = |name: &str| format!("approved .construct/scripts/tools/{name}.js");
            notes.extend(report(&mut g.generation, changes.into_iter(), label));
        }
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        if *seen == Some(g.generation) {
            return Refreshed { tools: None, notes };
        }
        *seen = Some(g.generation);
        let mut tools: Vec<Arc<dyn Tool>> =
            g.library.iter().map(|(_, t)| -> Arc<dyn Tool> { Arc::new(t.as_ref().clone()) }).collect();
        // The operator's script wins a name both have, even if the operator's
        // version failed to load.
        if let Some(lib) = self.kit.as_ref().and_then(|k| g.projects.get(k)) {
            let theirs = lib.iter().filter(|(n, _)| !g.library.has(n));
            tools.extend(theirs.map(|(_, t)| -> Arc<dyn Tool> { Arc::new(t.as_ref().clone()) }));
        }
        Refreshed { tools: Some(tools), notes }
    }
}

/// Status lines and notes for one library's `changes`, bumping
/// `generation` when the live set changed.
fn report(generation: &mut u64, changes: impl Iterator<Item = Change>, label: impl Fn(&str) -> String) -> Vec<Note> {
    let mut notes = Vec::new();
    for change in changes {
        match change {
            Change::Loaded { name } => {
                *generation += 1;
                status(&format!("loaded {}", label(&name)));
            }
            Change::Removed { name } => {
                *generation += 1;
                status(&format!("removed {}", label(&name)));
            }
            Change::Failed { name, error, kept } => {
                let tail = if kept { "keeping the previous version" } else { "not loaded" };
                let detail = crate::bridge::cap(&format!("{}: {error}; {tail}", label(&name)), 300);
                status(&detail);
                notes.push(Note { class: NOTE_CLASS.into(), kind: RELOAD_FAILED.into(), detail });
            }
        }
    }
    notes
}

fn status(line: &str) {
    eprintln!("construct: script {line}");
}
