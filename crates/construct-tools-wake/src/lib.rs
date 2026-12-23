//! `wake`: the agent sets its own wakes (#421, ADR 0079). A wake is a timer,
//! a command, a file or a log line that starts a turn when it fires.
//!
//! The design choice: what the agent sets alone dies with the process, and
//! only a person makes a wake outlive it. An ephemeral wake is a chain of
//! background jobs in this session (`live.rs`), capped in number, fires and
//! time, so text in watched data that talks the model into a wake can at
//! worst keep this session busy until it ends. A persistent wake is a
//! `[[wakes]]` entry in `config.toml`, written only after the user approves
//! that exact entry (an operation question, so a headless run with nobody to
//! ask is refused), and run by `construct watch` or `construct peer` from
//! their next start. The agent cannot pause, change or remove a persistent
//! wake: that stays the operator's edit.
//!
//! An optional tool crate (ADR 0064): the binary registers `WakeTools` as a
//! `ToolSource` when its `wake-tool` feature is on, handing it the same wake
//! sources it composes for `construct watch`.

mod live;
pub mod spec;

use construct_core::config::{Config, Paths, ToolsConfig};
use construct_core::jobs;
use construct_core::permission::{OperationAsk, add_wake};
use construct_core::tools::{Call, Ctx, Deck, Display, Group, Output, Tool, ToolError, ToolSource, arg, def, obj};
use construct_core::wake::{WakeSources, WakeStatus, socket};
use live::{Host, Live};
use serde_json::{Value, json};
use std::sync::Arc;

/// What the composition root registers: the `wake` tool over `sources`.
pub struct WakeTools(pub WakeSources);

impl ToolSource for WakeTools {
    fn tools(&self, _cfg: &ToolsConfig, _deck: &Deck, jobs: &jobs::Jobs) -> anyhow::Result<Vec<Arc<dyn Tool>>> {
        Ok(vec![Arc::new(WakeTool { sources: self.0.clone(), jobs: jobs.clone(), live: Live::default() })])
    }
}

pub struct WakeTool {
    sources: WakeSources,
    jobs: jobs::Jobs,
    live: Live,
}

/// The operation a persistent wake is approved as.
pub const PERSIST_OPERATION: &str = "wake.persist";

impl WakeTool {
    pub const NAME: &str = "wake";

    fn config(ctx: &Ctx) -> Result<(Paths, Config), ToolError> {
        let paths = Paths { home: ctx.home().to_path_buf() };
        let cfg = Config::load_in(&paths, ctx.cwd())
            .map_err(|e| ToolError::new("config", format!("reading config: {e:#}")))?;
        Ok((paths, cfg))
    }

    fn host(&self, ctx: &Ctx, call: &Call) -> Result<Host, ToolError> {
        let Some((journal, tx)) = call.sink() else {
            return Err("a wake needs a session to wake; this call has none".into());
        };
        let (paths, cfg) = Self::config(ctx)?;
        Ok(Host {
            sources: self.sources.clone(),
            source: live::source_ctx(ctx.cwd(), &paths, cfg.sandbox),
            jobs: self.jobs.clone(),
            sink: (journal, tx),
            call_id: call.id.clone(),
        })
    }

    fn list(&self, ctx: &Ctx) -> Result<Output, ToolError> {
        let mut lines = vec![];
        for r in self.live.rows() {
            let state = match &r.job {
                Some(j) => format!("job {j}"),
                None => "paused".into(),
            };
            lines.push(format!(
                "{} · {} · {} fires left · {} left · {state}",
                r.id,
                r.what,
                r.fires_left,
                live::span(r.left)
            ));
        }
        let persistent = Self::config(ctx).map(|(_, c)| c.wakes).unwrap_or_default();
        for t in &persistent {
            lines.push(format!(
                "{} · {} · persistent (config.toml; the operator changes it)",
                t.name,
                spec::describe(t)
            ));
        }
        if lines.is_empty() {
            return Ok(Output::plain("no wakes set"));
        }
        Ok(Output::plain(lines.join("\n")))
    }

    async fn create(&self, ctx: &Ctx, call: &Call, args: &Value) -> Result<Output, ToolError> {
        if args.get("persistent").and_then(Value::as_bool).unwrap_or(false) {
            return self.persist(ctx, args).await;
        }
        if self.live.len() >= spec::MAX_WAKES {
            return Err(
                format!("this session has {} wakes, which is the limit; remove one first", spec::MAX_WAKES).into()
            );
        }
        let (id, name) = self.live.reserve();
        let plan = spec::parse(args, &name)?;
        let (fires, lasts, what) = (plan.fires, plan.lasts, spec::describe(&plan.trigger));
        let host = self.host(ctx, call)?;
        let job = self.live.create(&host, id.clone(), plan)?;
        Ok(Output::plain(format!(
            "wake {id} set as job {job}: {what}. It fires at most {fires} time{} within {}, and ends with this process. You are told at a turn boundary each time it fires; don't poll.",
            if fires == 1 { "" } else { "s" },
            live::span(lasts)
        ))
        .with_data(json!({ "wake": id, "job": job, "persistent": false })))
    }

    async fn persist(&self, ctx: &Ctx, args: &Value) -> Result<Output, ToolError> {
        let name = spec::name(arg(args, "name"))?;
        let plan = spec::parse(args, &name)?;
        let (paths, cfg) = Self::config(ctx)?;
        if cfg.wakes.iter().any(|t| t.name == name) {
            return Err(format!("a persistent wake named {name:?} already exists; pick another name").into());
        }
        let detail = spec::entry(&plan.trigger);
        let ask = OperationAsk {
            operation: PERSIST_OPERATION.into(),
            scope: name.clone(),
            detail: format!("Add this wake to {}:\n\n{detail}", paths.config().display()),
            headline: Some("Keeps a wake past this session, for construct watch and construct peer:".into()),
            ..Default::default()
        };
        if !ctx.approve_operation(ask).await {
            return Err(ToolError::new(
                "not_approved",
                format!(
                    "the persistent wake {name:?} was not approved, so nothing was written. Only the user can approve one; set an ephemeral wake (persistent left out) if this session is enough."
                ),
            ));
        }
        add_wake(&paths, &plan.trigger).map_err(|e| ToolError::new("config", format!("{e:#}")))?;
        let live =
            matches!(socket::send(&paths, &socket::EmitRequest::Reload).await, Ok(socket::EmitReply::Reloaded { .. }));
        let next = if live {
            "The running watcher activated it now."
        } else {
            "`construct watch` and `construct peer` run it from their next start; it does not fire in this session."
        };
        Ok(Output::plain(format!(
            "added the persistent wake {name:?} to config.toml: {}. {next}",
            spec::describe(&plan.trigger)
        ))
        .with_data(json!({ "wake": name, "persistent": true })))
    }
}

#[async_trait::async_trait]
impl Tool for WakeTool {
    fn name(&self) -> &str {
        Self::NAME
    }
    fn group(&self) -> Group {
        Group::Wakes
    }
    fn definition(&self) -> Value {
        def(
            Self::NAME,
            "Be woken later: a wake starts a turn when its trigger fires (a timer, a sandboxed command's output, a file change, or a log line matching a regex). A wake you create lasts this session only, fires a limited number of times, and is delivered at a turn boundary, so don't poll or sleep. persistent=true instead asks the user to add it to config.toml for `construct watch`/`construct peer`; it needs a name and their approval. pause, resume and remove take a wake's id; list shows them all.",
            obj(
                json!({
                    "action": { "type": "string", "enum": ["list", "create", "pause", "resume", "remove"] },
                    "id": { "type": "string", "description": "The wake's id (pause, resume, remove)" },
                    "kind": { "type": "string", "enum": spec::KINDS },
                    "every": { "type": "string", "description": "timer/command: how often, like \"10m\" (at least 5s)" },
                    "command": { "type": "string", "description": "command: run each time; its output is the wake" },
                    "path": { "type": "string", "description": "file: a file, directory or glob to watch; log: the file to tail" },
                    "match": { "type": "string", "description": "log: the regex a new line must match" },
                    "debounce": { "type": "string", "description": "file/log: fold a burst into one fire, like \"2s\"" },
                    "note": { "type": "string", "description": "A reminder to yourself, shown with each fire" },
                    "fires": { "type": "integer", "description": "How many times it may fire (default 5, at most 50)" },
                    "for": { "type": "string", "description": "How long it lasts (default \"30m\", at most \"24h\")" },
                    "persistent": { "type": "boolean", "description": "Ask the user to keep it in config.toml instead" },
                    "name": { "type": "string", "description": "persistent: the wake's name in config.toml" }
                }),
                &["action"],
            ),
        )
    }
    fn display(&self) -> Display {
        Display { primary_arg: "kind", preview_lines: 6 }
    }
    fn wake_status(&self) -> Option<Arc<dyn WakeStatus>> {
        Some(Arc::new(self.live.clone()))
    }
    async fn call(&self, ctx: &Ctx, args: Value) -> Result<Output, ToolError> {
        self.call_with(ctx, &Call::detached(""), args).await
    }
    async fn call_with(&self, ctx: &Ctx, call: &Call, args: Value) -> Result<Output, ToolError> {
        let id = arg(&args, "id");
        match (arg(&args, "action"), id) {
            (Some("list"), _) => self.list(ctx),
            (Some("create"), _) => self.create(ctx, call, &args).await,
            (Some("pause"), Some(id)) => {
                self.live.pause(&self.jobs, id)?;
                Ok(Output::plain(format!("wake {id} paused; resume starts it again")))
            }
            (Some("resume"), Some(id)) => {
                let host = self.host(ctx, call)?;
                let job = self.live.resume(&host, id)?;
                Ok(Output::plain(format!("wake {id} resumed as job {job}")))
            }
            (Some("remove"), Some(id)) => {
                self.live.remove(&self.jobs, id)?;
                Ok(Output::plain(format!("wake {id} removed; it will not wake you")))
            }
            (Some(a @ ("pause" | "resume" | "remove")), None) => Err(format!("{a} needs the wake's id").into()),
            _ => Err("action must be list, create, pause, resume or remove".into()),
        }
    }
}
