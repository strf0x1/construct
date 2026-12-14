//! `script`: the agent proposes a JS tool or wake filter for this project
//! (#417's trust tiers, ADR 0079, #436). The agent writes
//! `.construct/scripts/tools/<name>.js` or `.construct/scripts/wakes/<name>.js`
//! with its usual tools; `propose` dry-runs it, shows the user that exact
//! source, and only on a yes copies it into the project's kit
//! (`$CONSTRUCT_HOME/projects/<id>/scripts/`), which the session's tool list
//! and the project's watch process read.
//!
//! The design choice: approval is a copy, not a mark. What runs is the
//! approved bytes in a place the agent cannot write, so editing the project
//! file afterwards changes nothing until it is proposed again, and nobody
//! has to trust a hash check at load time. The question is an operation
//! question, so it reaches the TUI, an ACP client or a peer's hub, and a
//! headless run with nobody to ask is refused. Withdrawing an approval
//! (`remove`) only takes a capability away, so it is not asked about.

use super::{ToolScripts, approved_dir, plain};
use crate::reload::FILE_MAX;
use crate::sandbox::Limits;
use crate::wake;
use construct_core::config::Paths;
use construct_core::permission::OperationAsk;
use construct_core::project;
use construct_core::sandbox::open;
use construct_core::tools::{Call, Ctx, Display, Group, Output, Tool, ToolError, arg, def, obj};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The operation an approval is asked as, for either kind of script.
pub const APPROVE_OPERATION: &str = "script.approve";

/// Which kind of script a proposal is for (#436): a tool the session runs,
/// or a wake filter the project's watch and peer processes run on events.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Tool,
    Wake,
}

impl Kind {
    /// Where a project keeps the scripts it proposes, under its root.
    fn project_dir(self) -> &'static str {
        match self {
            Kind::Tool => ".construct/scripts/tools",
            Kind::Wake => ".construct/scripts/wakes",
        }
    }

    /// Where an approved copy lives: in the kit, which the agent cannot write.
    fn approved_dir(self, kit: &Path) -> PathBuf {
        match self {
            Kind::Tool => approved_dir(kit),
            Kind::Wake => wake::approved_dir(kit),
        }
    }

    /// What it is called in prose.
    fn label(self) -> &'static str {
        match self {
            Kind::Tool => "tool",
            Kind::Wake => "wake filter",
        }
    }
}

pub(crate) struct Propose {
    scripts: ToolScripts,
    /// The `[script.wakes]` ceilings a wake proposal's dry-run runs under
    /// (#436): the same ones the project's watch gives a filter.
    wake_limits: Limits,
}

/// The session's project: where it proposes from, and the kit approvals go to.
struct Place {
    root: PathBuf,
    kit: PathBuf,
}

impl Place {
    fn of(ctx: &Ctx) -> Self {
        let paths = Paths { home: ctx.home().to_path_buf() };
        let root = project::detect(&paths, ctx.cwd()).map(|p| p.root).unwrap_or_else(|| ctx.cwd().to_path_buf());
        Self { root, kit: project::dir_for(&paths, ctx.cwd()) }
    }

    fn proposed(&self, kind: Kind, name: &str) -> PathBuf {
        self.root.join(kind.project_dir()).join(format!("{name}.js"))
    }

    fn approved(&self, kind: Kind, name: &str) -> PathBuf {
        kind.approved_dir(&self.kit).join(format!("{name}.js"))
    }
}

impl Propose {
    pub const NAME: &str = "script";

    pub(crate) fn new(scripts: ToolScripts, wake_limits: Limits) -> Self {
        Self { scripts, wake_limits }
    }

    async fn propose(&self, ctx: &Ctx, kind: Kind, name: &str) -> Result<Output, ToolError> {
        match kind {
            Kind::Tool => self.propose_tool(ctx, name).await,
            Kind::Wake => self.propose_wake(ctx, name).await,
        }
    }

    async fn propose_tool(&self, ctx: &Ctx, name: &str) -> Result<Output, ToolError> {
        let place = Place::of(ctx);
        let path = place.proposed(Kind::Tool, name);
        let rel = format!("{}/{}.js", Kind::Tool.project_dir(), name);
        let source = read(ctx, &path).map_err(|e| ToolError::new("not_found", format!("{rel}: {e}")))?;
        if self.scripts.operator_has(name) {
            return Err(format!(
                "the operator already has a tool script named {name:?}, which would win; pick another name"
            )
            .into());
        }
        self.scripts.check_project(name, &source, &place.kit).map_err(|e| {
            ToolError::new(
                "invalid",
                format!("{rel} does not load, so nothing was asked: {e}. Fix it and propose it again."),
            )
        })?;
        let approved = place.approved(Kind::Tool, name);
        if std::fs::read_to_string(&approved).is_ok_and(|a| a == source) {
            return Ok(Output::plain(format!(
                "{rel} is already approved as it is; the tool {name} is in the scripts group."
            )));
        }
        let ask = OperationAsk {
            operation: APPROVE_OPERATION.into(),
            scope: name.into(),
            detail: format!("Run {} as the tool {name} in this project's sessions:\n\n{source}", path.display()),
            headline: Some(
                "Lets a JS tool this project wrote run in its sessions, with the session's own tools and permissions:"
                    .into(),
            ),
            ..Default::default()
        };
        if !ctx.approve_operation(ask).await {
            return Err(ToolError::new(
                "not_approved",
                format!(
                    "the tool script {name:?} was not approved, so it will not run. Only the user can approve one."
                ),
            ));
        }
        install(&approved, &source).map_err(|e| ToolError::new("io", format!("saving the approved copy: {e}")))?;
        Ok(Output::plain(format!(
            "approved {rel} as the tool {name}. It joins the scripts group when the next turn starts (the tool list changes only between turns). What runs is the approved copy: a later edit to {rel} needs proposing again."
        ))
        .with_data(json!({ "tool": name, "approved": true })))
    }

    async fn propose_wake(&self, ctx: &Ctx, name: &str) -> Result<Output, ToolError> {
        let place = Place::of(ctx);
        let path = place.proposed(Kind::Wake, name);
        let rel = format!("{}/{}.js", Kind::Wake.project_dir(), name);
        let source = read(ctx, &path).map_err(|e| ToolError::new("not_found", format!("{rel}: {e}")))?;
        if wake::operator_has(ctx.home(), name) {
            return Err(format!(
                "the operator already has a wake script named {name:?}, which would win; pick another name"
            )
            .into());
        }
        wake::check(name, &source, &place.kit, &self.wake_limits).map_err(|e| {
            ToolError::new(
                "invalid",
                format!("{rel} does not load, so nothing was asked: {e}. Fix it and propose it again."),
            )
        })?;
        let approved = place.approved(Kind::Wake, name);
        if std::fs::read_to_string(&approved).is_ok_and(|a| a == source) {
            return Ok(Output::plain(format!(
                "{rel} is already approved as it is; the wake filter {name} runs in this project's watch and peer processes."
            )));
        }
        let ask = OperationAsk {
            operation: APPROVE_OPERATION.into(),
            scope: format!("wake:{name}"),
            detail: format!(
                "Run {} as the wake filter {name} in this project's watch and peer processes:\n\n{source}",
                path.display()
            ),
            headline: Some(
                "Lets a JS wake filter this project wrote run unattended on its events, with read-only tools:".into(),
            ),
            ..Default::default()
        };
        if !ctx.approve_operation(ask).await {
            return Err(ToolError::new(
                "not_approved",
                format!(
                    "the wake script {name:?} was not approved, so it will not run. Only the user can approve one."
                ),
            ));
        }
        install(&approved, &source).map_err(|e| ToolError::new("io", format!("saving the approved copy: {e}")))?;
        Ok(Output::plain(format!(
            "approved {rel} as the wake filter {name}. The project's watch and peer processes run it from their next event on (the list changes only between firings). What runs is the approved copy: a later edit to {rel} needs proposing again."
        ))
        .with_data(json!({ "wake": name, "approved": true })))
    }

    fn remove(&self, ctx: &Ctx, kind: Kind, name: &str) -> Result<Output, ToolError> {
        let approved = Place::of(ctx).approved(kind, name);
        match std::fs::remove_file(&approved) {
            Ok(()) => {
                let leaves = match kind {
                    Kind::Tool => "it leaves the tool list when the next turn starts",
                    Kind::Wake => "it stops running on the project's events",
                };
                Ok(Output::plain(format!(
                    "withdrew the approval of {name}; {leaves}. The file in {} is untouched.",
                    kind.project_dir()
                )))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(format!("this project has no approved {} script named {name:?}", kind.label()).into())
            }
            Err(e) => Err(ToolError::new("io", format!("removing the approved copy: {e}"))),
        }
    }

    fn list(&self, ctx: &Ctx) -> Result<Output, ToolError> {
        let place = Place::of(ctx);
        let mut lines = Vec::new();
        for s in self.scripts.operator_status() {
            let state = match (&s.error, s.live) {
                (None, _) => "live".to_string(),
                (Some(e), true) => format!("live, newest version broken: {e}"),
                (Some(e), false) => format!("broken: {e}"),
            };
            lines.push(format!("{} (the operator's): {state}", s.name));
        }
        lines.extend(project_list(ctx, &place, Kind::Tool, |name| self.scripts.operator_has(name)));
        for name in scripts_in(ctx, &wake::operator_dir(ctx.home())) {
            lines.push(format!("wake {name} (the operator's): every watch and peer process runs it on its events"));
        }
        lines.extend(project_list(ctx, &place, Kind::Wake, |name| wake::operator_has(ctx.home(), name)));
        if lines.is_empty() {
            lines.push(format!(
                "no scripts; write a tool in {}/<name>.js or a wake filter in {}/<name>.js and propose it",
                Kind::Tool.project_dir(),
                Kind::Wake.project_dir()
            ));
        }
        Ok(Output::plain(lines.join("\n")))
    }
}

/// One kind's project scripts as this session sees them: what was proposed
/// and what is approved, with the state of each pair.
fn project_list(ctx: &Ctx, place: &Place, kind: Kind, shadow: impl Fn(&str) -> bool) -> Vec<String> {
    let proposed = scripts_in(ctx, &place.root.join(kind.project_dir()));
    let approved: Vec<String> = std::fs::read_dir(kind.approved_dir(&place.kit))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".js").map(String::from))
        .filter(|n| plain(n))
        .collect();
    let mut names: Vec<&String> = proposed.iter().chain(&approved).collect();
    names.sort();
    names.dedup();
    let mut lines = Vec::new();
    for name in names {
        let ours = read(ctx, &place.proposed(kind, name)).ok();
        let theirs = std::fs::read_to_string(place.approved(kind, name)).ok();
        let state = match (ours, theirs) {
            (Some(o), Some(a)) if o == a => "approved",
            (Some(_), Some(_)) => "edited since it was approved; the approved version runs until you propose it again",
            (Some(_), None) => "not approved; propose it",
            (None, Some(_)) => "approved, though its file is gone; the approved version runs",
            (None, None) => continue,
        };
        let label = match kind {
            Kind::Tool => name.to_string(),
            Kind::Wake => format!("wake {name}"),
        };
        let shadow = if shadow(name) { " (the operator's of that name wins)" } else { "" };
        lines.push(format!("{label} ({}): {state}{shadow}", kind.project_dir()));
    }
    lines
}

/// A proposed script's text, read under the session's sandbox like any
/// file tool read.
fn read(ctx: &Ctx, path: &Path) -> Result<String, String> {
    let policy = ctx.policy();
    let meta = open::metadata(&policy, path)?;
    if !meta.is_file() {
        return Err("not a file".into());
    }
    if meta.len() > FILE_MAX {
        return Err(format!("{} bytes, over the {FILE_MAX}-byte limit", meta.len()));
    }
    String::from_utf8(open::read_file(&policy, path)?).map_err(|_| "not UTF-8 text".into())
}

/// The plain-named `*.js` files in `dir`, as the session's sandbox lists them.
fn scripts_in(ctx: &Ctx, dir: &Path) -> Vec<String> {
    open::list_dir(&ctx.policy(), dir)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|f| f.strip_suffix(".js").map(String::from))
        .filter(|n| plain(n))
        .collect()
}

/// Write the approved copy whole: a dot-named temp file the reloader skips,
/// renamed into place.
fn install(path: &Path, source: &str) -> std::io::Result<()> {
    let dir = path.parent().ok_or_else(|| std::io::Error::other("no parent directory"))?;
    std::fs::create_dir_all(dir)?;
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let tmp = dir.join(format!(".{name}.tmp"));
    std::fs::write(&tmp, source)?;
    std::fs::rename(&tmp, path)
}

#[async_trait::async_trait]
impl Tool for Propose {
    fn name(&self) -> &str {
        Self::NAME
    }
    fn group(&self) -> Group {
        Group::Scripts
    }
    fn definition(&self) -> Value {
        def(
            Self::NAME,
            "Give this project a JS script of its own: a tool, or a wake filter (`kind: \"wake\"`). A tool: write `.construct/scripts/tools/<name>.js` with `export const meta = { description: \"...\", schema: { type: \"object\", properties: { ... } } }; export async function run(args, ctx) { ... }`, returning text or JSON; it runs in this project's sessions from the next turn. A wake filter: write `.construct/scripts/wakes/<name>.js` with `export const wake = { on: [\"<trigger>\", ...] }; export async function onEvent(event, ctx) { ... }`, calling `ctx.wake({ summary })` to pass a matching event on or returning to drop it; it runs unattended in the project's watch and peer processes from their next event on. In either, ctx.tools.list() names what the script may call (a tool: this session's tools; a wake filter: only the read-only ones), await ctx.tools.call(name, args) (or ctx.tools.<name>(args)) runs one and resolves to its output (it rejects with a ToolCallError on a tool error; a command that exits non-zero resolves, its output ending [exit N]), and ctx.state.get/set/delete keeps JSON between runs; there are no files, network or timers otherwise. propose checks the script loads and asks the user to approve that exact source; only the approved copy runs, and a later edit needs proposing again. remove withdraws an approval; list shows every script and its state.",
            obj(
                json!({
                    "action": { "type": "string", "enum": ["list", "propose", "remove"] },
                    "name": { "type": "string", "description": "propose/remove: the script's file name without .js, which is the tool's or wake filter's name" },
                    "kind": { "type": "string", "enum": ["tool", "wake"], "description": "propose/remove: which kind of script; default tool" }
                }),
                &["action"],
            ),
        )
    }
    fn display(&self) -> Display {
        Display { primary_arg: "name", preview_lines: 4 }
    }
    async fn call(&self, ctx: &Ctx, args: Value) -> Result<Output, ToolError> {
        self.call_with(ctx, &Call::detached(""), args).await
    }
    async fn call_with(&self, ctx: &Ctx, _call: &Call, args: Value) -> Result<Output, ToolError> {
        let kind = match arg(&args, "kind") {
            None | Some("tool") => Kind::Tool,
            Some("wake") => Kind::Wake,
            Some(_) => return Err(ToolError::new("bad_args", "kind must be \"tool\" or \"wake\"")),
        };
        let name = arg(&args, "name").map(str::trim);
        match (arg(&args, "action"), name) {
            (Some("list"), _) => self.list(ctx),
            (Some(a @ ("propose" | "remove")), None) => Err(format!("{a} needs the script's name").into()),
            (Some("propose" | "remove"), Some(n)) if !plain(n) => {
                Err(format!("{n:?} is not a script name: letters, digits, _ or -").into())
            }
            (Some("propose"), Some(n)) => self.propose(ctx, kind, n).await,
            (Some("remove"), Some(n)) => self.remove(ctx, kind, n),
            _ => Err("action must be list, propose or remove".into()),
        }
    }
}
