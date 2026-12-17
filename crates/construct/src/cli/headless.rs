//! `construct run`: one prompt without a terminal. Events print as they happen
//! (`--json` prints them all); the run is over when the turn is and, after it,
//! every background job it left has ended and had its turn.

use anyhow::Result;
use construct_core::agent::{Agent, Event};
use construct_core::config::{Config, Paths};
use construct_core::llm;
use construct_core::tools::ToolSources;
use std::io::Write;

/// Say on stderr, once, that this machine can't sandbox commands: where the
/// operator of a run, a watch, ACP or a peer looks (ADR 0087). The TUI shows
/// it on its splash and status line instead.
pub(super) fn warn_unsandboxed(cfg: &Config) {
    if let Some(f) = cfg.sandbox.fallback_in_force() {
        eprintln!("construct: warning: {}", construct_core::config::sandbox_warning(f));
    }
}

/// What to run: the prompt, how to print it, and whether to learn after.
pub(super) struct Prompt {
    pub(super) text: String,
    pub(super) json: bool,
    pub(super) learn: bool,
}

pub(super) async fn run(
    cfg: Config,
    paths: Paths,
    resume: Option<String>,
    prompt: Prompt,
    model_override: Option<String>,
    sources: ToolSources,
) -> Result<()> {
    let Prompt { text, json, learn } = prompt;
    let learn = learn && cfg.learn.enabled;
    let mut cfg = cfg;
    llm::overlay::prepare(&mut cfg, &paths, None).await;
    for w in cfg.shadowed() {
        eprintln!("construct: {w}");
    }
    let cwd = std::env::current_dir()?;
    let mut agent = Agent::new_with_tools(cfg, paths, cwd, resume, model_override.as_deref(), &sources)?;
    // Overlaps the model's TLS handshake with routing.
    agent.warm();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Event>();
    let printer = tokio::spawn(async move {
        let mut out = std::io::stdout();
        let mut err = std::io::stderr();
        let mut failed = false;
        let mut at_line_start = true;
        while let Some(ev) = rx.recv().await {
            if json {
                let _ = writeln!(out, "{}", serde_json::to_string(&ev).unwrap_or_default());
                let _ = out.flush();
                if matches!(ev, Event::Error { .. }) {
                    failed = true;
                }
                continue;
            }
            match ev {
                Event::Text { text } => {
                    let _ = write!(out, "{text}");
                    let _ = out.flush();
                    at_line_start = text.ends_with('\n');
                }
                Event::ToolStart { name, args, .. } => {
                    if !at_line_start {
                        let _ = writeln!(out);
                        at_line_start = true;
                    }
                    let _ = writeln!(err, "· {name} {}", construct_core::text::truncate(&args.replace('\n', " "), 160));
                }
                Event::ToolEnd { ok: false, output, .. } => {
                    let _ = writeln!(err, "  ✗ {}", construct_core::text::truncate(&output.replace('\n', " "), 200));
                }
                Event::Recovered { message } => {
                    let _ = writeln!(err, "{message}");
                }
                Event::Error { message } => {
                    failed = true;
                    let _ = writeln!(err, "error: {message}");
                }
                Event::TurnEnd { .. } if !at_line_start => {
                    let _ = writeln!(out);
                }
                _ => {}
            }
        }
        failed
    });
    let cancel = agent.canceller();
    let (turn, mut interrupted) = interruptible(agent.turn(&text, &tx), &cancel).await;
    turn?;
    // Jobs the turn left running: wait for each ending and give it a turn, so
    // the run is not over while work it asked for is. The jobs' own time
    // limits bound this, and Ctrl-C cancels them.
    while !interrupted {
        let next = tokio::select! {
            n = agent.next_wake() => n,
            _ = tokio::signal::ctrl_c() => break,
        };
        if !next {
            break;
        }
        let (woke, stopped) = interruptible(agent.wake(&tx), &cancel).await;
        woke?;
        interrupted = stopped;
    }
    // Ctrl-C (or the end of the run) leaves nothing running, and the journal
    // says so.
    if interrupted || agent.jobs().running() > 0 {
        agent.stop_jobs().await;
    }
    // The turn is over: close the MCP servers so they drain a pending
    // notification and exit before this process does (the sandbox helper would
    // otherwise sweep one that has not read it yet).
    agent.stop_mcp().await;
    drop(tx);
    let failed = printer.await.unwrap_or(true);
    if learn {
        agent.spawn_detached_learning();
    }
    if failed {
        std::process::exit(1);
    }
    Ok(())
}

/// Run a turn that Ctrl-C interrupts rather than kills: the turn is asked to
/// stop and still ends properly, so the journal records it as interrupted.
/// Whether it was interrupted comes back with its result.
async fn interruptible<T>(
    turn: impl std::future::Future<Output = Result<T>>,
    cancel: &tokio::sync::watch::Sender<bool>,
) -> (Result<T>, bool) {
    tokio::pin!(turn);
    let mut interrupted = false;
    loop {
        tokio::select! {
            r = &mut turn => return (r, interrupted),
            _ = tokio::signal::ctrl_c(), if !interrupted => {
                cancel.send_replace(true);
                interrupted = true;
            }
        }
    }
}
