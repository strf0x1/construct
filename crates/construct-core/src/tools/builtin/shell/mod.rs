//! Run shell commands. bash without -l (no profile scripts on the hot path),
//! stderr folded into stdout so ordering is kept. Every call runs under the
//! sandbox helper, which kills whatever the command left running when it
//! ends; a timeout or an interrupt asks the helper to stop (SIGTERM) so it can
//! sweep, and only then kills the process group. The helper's stderr is its
//! report of what it stopped.

mod exit;
mod gate;
mod github_env;
mod inspect;
mod job;
mod pipeline;

use crate::config::ShellConfig;
use crate::permission::{Access, blocked_in};
use crate::sandbox::report::{parse_report, swept_note};
use crate::sandbox::{GRACE, Policy, StopOnDrop};
use crate::tools::ctx::SHELL_STOP_AFTER;
use crate::tools::{
    Call, Ctx, Deck, Display, Group, Output, OutputKind, SHELL_NAME, Tool, ToolError, ToolKind, ToolSources, def, obj,
};
use serde_json::{Value, json};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;

const DEFAULT_TIMEOUT_S: u64 = 120;
const MAX_TIMEOUT_S: u64 = 1800;

pub struct Shell {
    /// The longest a background command runs, in seconds.
    background_timeout: u64,
    /// Sources the catalog was built with, for linked-worktree failure hints.
    sources: ToolSources,
    /// Deck surfaces active in this session, for gating Deck-only hints.
    deck: Deck,
    /// The session's background job registry.
    jobs: crate::jobs::Jobs,
}

impl Shell {
    pub const NAME: &str = SHELL_NAME;
    /// Old names, still accepted in config, agent definitions and calls; never offered (ADR 0046).
    pub const ALIASES: &[&str] = &["shell"];

    pub fn new(cfg: &ShellConfig) -> Self {
        Self {
            background_timeout: cfg.background_timeout.max(1),
            sources: ToolSources::default(),
            deck: Deck::default(),
            jobs: crate::jobs::Jobs::new(&Default::default()),
        }
    }

    pub fn with_sources(mut self, sources: ToolSources) -> Self {
        self.sources = sources;
        self
    }
    pub fn with_deck(mut self, deck: Deck) -> Self {
        self.deck = deck;
        self
    }
    pub fn with_jobs(mut self, jobs: crate::jobs::Jobs) -> Self {
        self.jobs = jobs;
        self
    }
}

#[async_trait::async_trait]
impl Tool for Shell {
    fn name(&self) -> &'static str {
        Self::NAME
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Execute
    }
    fn group(&self) -> Group {
        Group::Core
    }
    fn definition(&self) -> Value {
        def(
            Self::NAME,
            "Run a bash command and return its combined stdout/stderr. Use for builds, tests, git, and shell commands — use the dedicated file read, search, glob, edit, and write tools for inspecting or modifying files. Default timeout 120s. background = true returns a job id at once and you are told when it ends: use it to wait on CI or a long build, with a command that exits on what you wait for.",
            obj(
                json!({
                    "command": { "type": "string" },
                    "workdir": { "type": "string", "description": "Directory to run in; defaults to the session's" },
                    "timeout": { "type": "integer", "description": "Seconds, max 1800" },
                    "background": { "type": "boolean", "description": "Run as a background job" }
                }),
                &["command"],
            ),
        )
    }
    fn display(&self) -> Display {
        Display { primary_arg: "command", preview_lines: 4 }
    }
    /// A command that ran, whatever its exit code; a timeout, interrupt or
    /// signal is still a failure.
    fn returns(&self) -> Option<Value> {
        Some(obj(
            json!({
                "output": { "type": "string", "description": "stdout and stderr together" },
                "exit": { "type": "integer", "description": "The exit code; absent for a background job" },
                "job": { "type": "string", "description": "The background job's id" }
            }),
            &["output"],
        ))
    }
    async fn call(&self, ctx: &Ctx, a: Value) -> Result<Output, ToolError> {
        self.call_with(ctx, &Call::detached(""), a).await
    }
    async fn call_with(&self, ctx: &Ctx, call: &Call, a: Value) -> Result<Output, ToolError> {
        let r = run(ctx, call, self, &a).await;
        r.map(|o| o.with_kind(OutputKind::Tail)).map_err(|e| ToolError { kind: OutputKind::Tail, ..e })
    }
}

/// Most times one call may be run again after the user widens the sandbox for
/// it: a read refused, then the write that follows it.
const MAX_ASKS: usize = 2;

/// Blocked shell calls in one turn from which every result tells the model to
/// stop searching and ask, no more prompts are shown, and a command that
/// names a path outside the sandbox is not run at all (#64): a weak model
/// reads past the words, but not past a refusal.
pub const STOP_AFTER: usize = SHELL_STOP_AFTER;

async fn run(ctx: &Ctx, call: &Call, shell: &Shell, a: &Value) -> Result<Output, ToolError> {
    let command = a.get("command").and_then(Value::as_str).ok_or("command is required")?;
    let timeout = a.get("timeout").and_then(Value::as_u64).unwrap_or(DEFAULT_TIMEOUT_S).clamp(1, MAX_TIMEOUT_S);
    let cwd = a
        .get("workdir")
        .and_then(Value::as_str)
        .map(|d| ctx.resolve_path(d))
        .unwrap_or_else(|| ctx.cwd().to_path_buf());
    ctx.can_path(Shell::NAME, Access::Read, &cwd).await?;
    let gate::Checked { mut policy, named, stopped, declined } = gate::check(ctx, command, &cwd).await?;
    if a.get("background").and_then(Value::as_bool).unwrap_or(false) {
        let job = job::start(ctx, shell, call, command, &cwd, &policy, a.get("timeout"))?;
        let (text, data) = ctx.annotate_shell_sandbox(job.text, &named, &policy, false);
        let value = json!({ "output": text, "job": job.id });
        return Ok(match data {
            Some(d) => Output::plain(text).with_data(json!({ "job": job.id, "sandbox": d["sandbox"] })),
            None => Output::plain(text).with_data(json!({ "job": job.id })),
        }
        .with_value(value));
    }
    let mut asks = 0;
    let r = loop {
        let r = run_once(ctx, call, &policy, shell, command, &cwd, timeout).await;
        // A Landlock denial is otherwise visible only in the command's own
        // output, so asking comes after the fact: the user sees which paths
        // it named and that approving runs the command again.
        let Err(e) = &r else { break r };
        if e.code != "exit" || asks == MAX_ASKS || stopped {
            break r;
        }
        let Some((access, paths)) = blocked_in(&policy, command, &e.message) else { break r };
        let paths: Vec<_> = paths.into_iter().filter(|p| !declined.contains(p)).collect();
        if paths.is_empty() {
            break r;
        }
        let Some(extra) = ctx.ask_shell(command, access, paths, false).await else { break r };
        policy = match access {
            Access::Read => policy.widened(&extra, &[]),
            Access::Write => policy.widened(&[], &extra),
        };
        asks += 1;
    };
    // Whatever the exit code, name what the output shows was refused, and
    // count it as a block: `| head` turns a denial into exit 0 (#553). Exit 0
    // is never asked about and run again, since it may have changed things;
    // the next call that names the path is asked about ahead.
    let named =
        match blocked_in(&policy, command, r.as_ref().map_or_else(|e| e.message.as_str(), |(out, _)| out.as_str())) {
            Some((access, paths)) => named.with_found(access, paths),
            None => named,
        };
    match r {
        Ok((mut out, failed_stage)) => {
            if let Some(hint) = exit::non_fs_hint(&policy, &out) {
                out.push_str(hint);
            }
            let value = json!({ "output": out, "exit": 0 });
            let (text, data) = ctx.annotate_shell_sandbox(out, &named, &policy, false);
            let verified = !failed_stage && !inspect::is_inspection_command(command);
            let o = Output::plain(text).with_value(value).with_verified(verified);
            Ok(match data {
                Some(d) => o.with_data(d),
                None => o,
            })
        }
        Err(mut e) => {
            let hinted = e.message.contains("[sandbox:") && !exit::is_ps_only_hint(&e.message);
            let (text, data) = ctx.annotate_shell_sandbox(std::mem::take(&mut e.message), &named, &policy, hinted);
            e.message = text;
            e.data = data.map(Box::new).or(e.data);
            Err(e)
        }
    }
}

async fn run_once(
    ctx: &Ctx,
    call: &Call,
    policy: &Policy,
    shell_tool: &Shell,
    command: &str,
    cwd: &std::path::Path,
    timeout: u64,
) -> Result<(String, bool), ToolError> {
    let gh = github_env::prepare(ctx, policy, cwd, ctx.cancel_signal(), true)?;
    let shell = if std::path::Path::new("/bin/bash").exists() { "/bin/bash" } else { "/bin/sh" };
    let (mut cmd, capture) = pipeline::build(&gh.policy, shell, command, &gh.env);
    cmd.current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.env("CONSTRUCT", "1").env("GIT_PAGER", "cat").env("PAGER", "cat").process_group(0);
    let started = Instant::now();
    let mut child = cmd.spawn().map_err(|e| crate::sandbox::spawn_error(&e))?;
    let mut guard = StopOnDrop(child.id());
    let (Some(mut stdout), Some(mut stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err("spawn failed: no pipes".into());
    };
    let mut cancel = ctx.cancel_signal();
    let mut timer = github_env::PauseableTimer::new(Duration::from_secs(timeout), gh.pause);
    let mut buf = Vec::new();
    let mut chunk = [0u8; 16384];
    let mut live = call.output_stream();
    let mut stopped: Option<&str> = None;
    let mut dropped_bytes = 0usize;
    loop {
        tokio::select! {
            n = stdout.read(&mut chunk) => match n {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let live_clean = ctx.redact(&String::from_utf8_lossy(&chunk[..n]));
                    live.push(live_clean.text.as_bytes());
                    // Keep memory bounded on runaway output: head + rolling tail.
                    buf.extend_from_slice(&chunk[..n]);
                    if buf.len() > 8 * 1024 * 1024 {
                        let keep = buf.split_off(buf.len() - 4 * 1024 * 1024);
                        dropped_bytes += buf.len().saturating_sub(64 * 1024);
                        buf.truncate(64 * 1024);
                        buf.extend_from_slice(format!("\n[… {dropped_bytes} bytes of middle output dropped …]\n").as_bytes());
                        buf.extend_from_slice(&keep);
                    }
                }
            },
            _ = live.ready() => live.flush(),
            _ = timer.wait() => { stopped = Some("timed out"); break; }
            _ = cancel.changed() => { if *cancel.borrow() { stopped = Some("interrupted"); break; } }
        }
    }
    live.flush();
    if stopped.is_some() {
        guard.stop();
    }
    let status = match tokio::time::timeout(GRACE, child.wait()).await {
        Ok(s) => s.ok(),
        Err(_) => {
            guard.kill_group();
            child.wait().await.ok()
        }
    };
    guard.0 = None;
    let elapsed = started.elapsed();
    let mut report = Vec::new();
    let _ = tokio::time::timeout(GRACE, stderr.read_to_end(&mut report)).await;
    let report = parse_report(&String::from_utf8_lossy(&report));
    let mut out = ctx.cap_output("shell", &String::from_utf8_lossy(&buf));
    out.push_str(&report.other);
    if out.is_empty() {
        out.push_str("(no output)");
    }
    let note = swept_note(report.swept.clone());
    if !note.is_empty() {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&note);
    }
    let failed_stage = pipeline::annotate(&mut out, command, stopped.is_some(), capture.as_deref());
    let code = status.and_then(|s| s.code());
    match (stopped, code) {
        _ if report.memory.is_some() => Err(ToolError::new("memory", format!("{out}\n{}", report.memory_note()))),
        (Some(why), _) => Err(ToolError::new(
            if why == "timed out" { "timeout" } else { "interrupted" },
            format!("{out}\n[{why} after {:.1}s]", elapsed.as_secs_f32()),
        )),
        (None, Some(0)) => Ok((out, failed_stage)),
        (None, Some(c)) => {
            let hint = exit::hint(policy, cwd, &shell_tool.sources, &shell_tool.deck, &out);
            let value = json!({ "output": format!("{out}{hint}"), "exit": c });
            Err(ToolError::new("exit", format!("{out}\n[exit {c}]{hint}")).with_value(value))
        }
        (None, None) => Err(ToolError::new("signal", format!("{out}\n[killed by signal]"))),
    }
}
