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
//! (`remove`) only takes a capability away, so it is not asked about. This
//! module sits above both `tool` and `wake` (and implements `ToolSource` for
//! `ToolScripts`) so the crate stays acyclic.

mod files;

use crate::sandbox::Limits;
use crate::tool::{self, ToolScripts, plain};
use crate::wake;
use construct_core::config::ToolsConfig;
use construct_core::jobs::Jobs;
use construct_core::permission::OperationAsk;
use construct_core::tools::live::LiveTools;
use construct_core::tools::{Call, Ctx, Deck, Display, Group, Output, Tool, ToolError, ToolSource, arg, def, obj};
use files::{Place, install, list_all, read};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The operation an approval is asked as, for either kind of script.
pub const APPROVE_OPERATION: &str = "script.approve";

/// Which kind of script a proposal is for (#436): a tool the session runs,
/// or a wake filter the project's watch and peer processes run on events.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Tool,
    Wake,
}

impl Kind {
    /// Where a project keeps the scripts it proposes, under its root.
    pub(super) fn project_dir(self) -> &'static str {
        match self {
            Kind::Tool => ".construct/scripts/tools",
            Kind::Wake => ".construct/scripts/wakes",
        }
    }

    /// Where an approved copy lives: in the kit, which the agent cannot write.
    pub(super) fn approved_dir(self, kit: &Path) -> PathBuf {
        match self {
            Kind::Tool => tool::approved_dir(kit),
            Kind::Wake => wake::approved_dir(kit),
        }
    }

    fn script_noun(self) -> &'static str {
        match self {
            Kind::Tool => "tool script",
            Kind::Wake => "wake script",
        }
    }

    fn scope(self, name: &str) -> String {
        match self {
            Kind::Tool => name.into(),
            Kind::Wake => format!("wake:{name}"),
        }
    }

    fn headline(self) -> &'static str {
        match self {
            Kind::Tool => {
                "Lets a JS tool this project wrote run in its sessions, with the session's own tools and permissions:"
            }
            Kind::Wake => {
                "Lets a JS wake filter this project wrote run unattended on its events, with read-only tools:"
            }
        }
    }

    fn detail(self, path: &Path, name: &str, source: &str) -> String {
        match self {
            Kind::Tool => format!("Run {} as the tool {name} in this project's sessions:\n\n{source}", path.display()),
            Kind::Wake => format!(
                "Run {} as the wake filter {name} in this project's watch and peer processes:\n\n{source}",
                path.display()
            ),
        }
    }

    fn already_approved(self, rel: &str, name: &str) -> String {
        match self {
            Kind::Tool => format!("{rel} is already approved as it is; the tool {name} is in the scripts group."),
            Kind::Wake => format!(
                "{rel} is already approved as it is; the wake filter {name} runs in this project's watch and peer processes."
            ),
        }
    }

    fn approved_reply(self, rel: &str, name: &str) -> String {
        match self {
            Kind::Tool => format!(
                "approved {rel} as the tool {name}. It joins the scripts group when the next turn starts (the tool list changes only between turns). What runs is the approved copy: a later edit to {rel} needs proposing again."
            ),
            Kind::Wake => format!(
                "approved {rel} as the wake filter {name}. The project's watch and peer processes run it from their next event on (the list changes only between firings). What runs is the approved copy: a later edit to {rel} needs proposing again."
            ),
        }
    }

    fn data_key(self) -> &'static str {
        match self {
            Kind::Tool => "tool",
            Kind::Wake => "wake",
        }
    }
}

pub(crate) struct Propose {
    scripts: ToolScripts,
    /// The `[script.wakes]` ceilings a wake proposal's dry-run runs under
    /// (#436): the same ones the project's watch gives a filter.
    wake_limits: Limits,
}

impl Propose {
    pub const NAME: &str = "script";

    pub(crate) fn new(scripts: ToolScripts, wake_limits: Limits) -> Self {
        Self { scripts, wake_limits }
    }

    fn operator_has(&self, ctx: &Ctx, kind: Kind, name: &str) -> bool {
        match kind {
            Kind::Tool => self.scripts.operator_has(name),
            Kind::Wake => wake::operator_has(ctx.home(), name),
        }
    }

    fn dry_run(&self, kind: Kind, name: &str, source: &str, kit: &Path) -> Result<(), String> {
        match kind {
            Kind::Tool => self.scripts.check_project(name, source, kit),
            Kind::Wake => wake::check(name, source, kit, &self.wake_limits),
        }
    }

    async fn propose(&self, ctx: &Ctx, kind: Kind, name: &str) -> Result<Output, ToolError> {
        let place = Place::of(ctx);
        let path = place.proposed(kind, name);
        let rel = format!("{}/{}.js", kind.project_dir(), name);
        let source = read(ctx, &path).map_err(|e| ToolError::new("not_found", format!("{rel}: {e}")))?;
        if self.operator_has(ctx, kind, name) {
            return Err(format!(
                "the operator already has a {} named {name:?}, which would win; pick another name",
                kind.script_noun()
            )
            .into());
        }
        self.dry_run(kind, name, &source, &place.kit).map_err(|e| {
            ToolError::new(
                "invalid",
                format!("{rel} does not load, so nothing was asked: {e}. Fix it and propose it again."),
            )
        })?;
        let approved = place.approved(kind, name);
        if std::fs::read_to_string(&approved).is_ok_and(|a| a == source) {
            return Ok(Output::plain(kind.already_approved(&rel, name)));
        }
        let ask = OperationAsk {
            operation: APPROVE_OPERATION.into(),
            scope: kind.scope(name),
            detail: kind.detail(&path, name, &source),
            headline: Some(kind.headline().into()),
            ..Default::default()
        };
        if !ctx.approve_operation(ask).await {
            return Err(ToolError::new(
                "not_approved",
                format!(
                    "the {} {name:?} was not approved, so it will not run. Only the user can approve one.",
                    kind.script_noun()
                ),
            ));
        }
        install(&approved, &source).map_err(|e| ToolError::new("io", format!("saving the approved copy: {e}")))?;
        Ok(Output::plain(kind.approved_reply(&rel, name)).with_data(json!({ kind.data_key(): name, "approved": true })))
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
                Err(format!("this project has no approved {} named {name:?}", kind.script_noun()).into())
            }
            Err(e) => Err(ToolError::new("io", format!("removing the approved copy: {e}"))),
        }
    }
}

impl ToolSource for ToolScripts {
    fn tools(&self, cfg: &ToolsConfig, _deck: &Deck, _jobs: &Jobs) -> anyhow::Result<Vec<Arc<dyn Tool>>> {
        let script = self.script_config();
        let wake_limits = Limits::from_cfg(script.wakes.memory_mb, &script.wakes.timeout, script.wakes.output_kb)
            .map_err(anyhow::Error::msg)?;
        let mut tools: Vec<Arc<dyn Tool>> = vec![Arc::new(Propose::new(self.clone(), wake_limits))];
        if let Some(code) = self.codemode(cfg)? {
            tools.push(code);
        }
        Ok(tools)
    }

    fn live(&self, _cfg: &ToolsConfig, kit: Option<&Path>) -> Option<Arc<dyn LiveTools>> {
        Some(self.live_view(kit))
    }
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
            (Some("list"), _) => Ok(Output::plain(list_all(&self.scripts, ctx, &self.wake_limits))),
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
