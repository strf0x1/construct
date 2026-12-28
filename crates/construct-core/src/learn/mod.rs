//! The learning pass. A review agent reads a digest of the session and may
//! only touch memory and skills. It runs in the background: as a task while
//! the TUI is open, and as a detached `construct learn` process when a
//! session ends, so quitting never waits on it.
//!
//! The review prompts adapt Hermes's (agent/background_review.py): embed
//! corrections in the skill that governs the task, prefer patching an
//! existing class-level skill to minting a narrow new one, and never encode
//! transient environment failures as rules.

mod ask;
mod curator;
mod evidence;
mod gate;
mod hybrid;
mod ledger;
mod overlap;
pub mod playbook;
mod prompts;
pub mod report;
mod review;
mod scope;
mod scripts;
mod stretch;
mod transient;
pub mod workflow;

pub use curator::curate;
pub use gate::{Gate, gate, gate_parts};
pub use ledger::{Observation, ledger};
pub use review::review;
pub use stretch::Stretch;

use crate::config::{Config, Effort, Paths};
use crate::llm::{self, Message};
use crate::memory::Store;
use crate::tools::{Catalog, Ctx, ToolError, ToolSources};
use anyhow::Result;
use ask::ask_json_usage;
use serde_json::{Value, json};

pub use crate::config::learn::{CORRECTIONS, HYBRID, PLAYBOOK, SCRIPTS, SKILLS, WORKFLOW};

/// For the strategies that replace the review (`playbook`, `workflow`,
/// `hybrid`), or for `scripts` (script proposals only): learn from `stretch`
/// with one call. `hybrid` asks `gate::evidence` first, so a session with
/// nothing in it costs no call; the other two reflect every time. `scripts`
/// skips ordinary review entirely so a script-tools eval has no incidental
/// skill or playbook learning. `None` for the strategies that go through
/// `gate` and `review`. Learned script tools ride every strategy when
/// `[learn] script_tools` is on.
pub async fn distill(
    cfg: &Config,
    paths: &Paths,
    session: &str,
    stretch: &Stretch,
    sources: &ToolSources,
) -> Option<Result<Outcome>> {
    let outcome = match cfg.learn.strategy.as_str() {
        PLAYBOOK => Some(playbook::reflect(cfg, paths, stretch).await),
        WORKFLOW => Some(workflow::induce(cfg, paths, stretch).await),
        HYBRID => {
            let g = gate::evidence(cfg, &stretch.messages).await;
            log_line(paths, &format!("session {session}: gate {} {} -> {:?}", g.source, g.note, g.kind));
            if g.kind.is_none() {
                Some(Ok(Outcome::empty("Nothing to learn.")))
            } else {
                Some(hybrid::reflect(cfg, paths, stretch).await.map(|mut o| {
                    if g.source == "jev" {
                        o.usage.jev_calls += 1;
                    }
                    o
                }))
            }
        }
        SCRIPTS => Some(Ok(Outcome::empty("Nothing to learn."))),
        _ => None,
    }?;
    Some(scripts::add(cfg, paths, stretch, sources, outcome).await)
}

/// Run only the learned-script proposal (non-hybrid review strategies), for
/// callers whose cheap gate found no ordinary review evidence. It still costs
/// no model call when nothing recurs or every sequence is covered.
pub async fn scripts_only(cfg: &Config, paths: &Paths, stretch: &Stretch, sources: &ToolSources) -> Result<Outcome> {
    scripts::add(cfg, paths, stretch, sources, Ok(Outcome::empty("Nothing to learn."))).await
}

/// What the configured strategy adds to the system prompt. Only `playbook`,
/// `hybrid` (the same playbook; its skills are in the project skill index)
/// and `workflow` keep a store of their own; the others add nothing and
/// touch no files.
pub fn prompt_block(strategy: &str, memory: &Store) -> String {
    let kit = memory.kit_dir();
    match strategy {
        PLAYBOOK | HYBRID => playbook::prompt_block(memory.dir(), kit),
        WORKFLOW => workflow::prompt_block(kit),
        _ => String::new(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Memory,
    Skills,
    Both,
}

pub struct Outcome {
    pub summary: String,
    pub actions: Vec<String>,
    pub usage: crate::event::payload::LearnUsage,
}

impl Outcome {
    pub fn empty(summary: impl Into<String>) -> Self {
        Self { summary: summary.into(), actions: vec![], usage: Default::default() }
    }
}

pub fn record_usage(paths: &Paths, cwd: &std::path::Path, session: &str, usage: &crate::event::payload::LearnUsage) {
    if usage.calls == 0 && usage.jev_calls == 0 && usage.skills_written.is_empty() {
        return;
    }
    let file = crate::journal::path(paths, cwd);
    if !file.exists() {
        return;
    }
    if let Ok(db) = crate::journal::Journal::open(&file) {
        let _ = db.append(session, &crate::event::Event::LearnUsage(usage.clone()));
    }
}

/// The learner only gets memory and skill tools, but its context still
/// carries a sandbox: read-only, so nothing it does can write the workspace.
/// Its catalog is built from the same `[tools]` config and the binary's
/// `sources` as the session's, so a disabled tool doesn't exist here either,
/// and a build without the memory and skill crates has nothing to learn with.
fn learner(
    cfg: &Config,
    paths: &Paths,
    memory: Store,
    rx: tokio::sync::watch::Receiver<bool>,
    sources: &ToolSources,
) -> Result<(Ctx, Catalog)> {
    let cwd = std::env::current_dir().unwrap_or_default();
    let memory = memory.with_project(paths, &cwd);
    let mut sb = cfg.sandbox.clone();
    if sb.mode != "off" {
        sb.mode = "read-only".into();
    }
    let policy = crate::sandbox::Policy::new(&sb, &cwd, paths);
    let perms = std::sync::Arc::new(
        crate::permission::Perms::new(paths, policy).with_tools(crate::tools::policy_tools(sources)),
    );
    let ctx = Ctx::with_perms(cwd, paths.clone(), memory, rx, perms);
    Ok((ctx, Catalog::build_extended(&cfg.tools, None, &crate::tools::Deck::default(), sources)?))
}

#[expect(
    clippy::too_many_arguments,
    reason = "stage and model identify the usage row; bundling them hides the call sites"
)]
async fn run_loop(
    client: &llm::Client,
    model: &str,
    stage: &str,
    ctx: &Ctx,
    catalog: &Catalog,
    mut msgs: Vec<Message>,
    defs: &[Value],
    max: u32,
) -> Result<Outcome> {
    let started = std::time::Instant::now();
    let mut usage =
        crate::event::payload::LearnUsage { stage: stage.to_string(), model: model.to_string(), ..Default::default() };
    let allowed: Vec<String> =
        defs.iter().filter_map(|d| d.pointer("/function/name").and_then(Value::as_str).map(String::from)).collect();
    let mut actions = Vec::new();
    for _ in 0..max {
        let c = client
            .complete(llm::Request {
                model,
                messages: &msgs,
                tools: defs,
                max_tokens: Some(4000),
                temperature: None,
                effort: Effort::Default,
                images: false,
            })
            .await?;
        usage.calls += 1;
        usage.prompt += c.usage.prompt_tokens;
        usage.completion += c.usage.completion_tokens;
        usage.cached += c.usage.cached_tokens;
        if let Some(cost) = c.usage.cost {
            usage.cost = Some(usage.cost.unwrap_or(0.0) + cost);
        }
        let m = c.message;
        msgs.push(m.clone());
        if m.tool_calls.is_empty() {
            usage.ms = started.elapsed().as_millis() as u64;
            return Ok(Outcome { summary: m.content.unwrap_or_default().trim().to_string(), actions, usage });
        }
        for call in &m.tool_calls {
            let out = if allowed.contains(&call.function.name) {
                catalog.call(ctx, &call.function.name, &call.function.arguments).await
            } else {
                Err(ToolError::from(format!("{} isn't available in the learning pass", call.function.name)))
            };
            let text = match &out {
                Ok(o) => o.text.clone(),
                Err(e) => format!("Error: {e}"),
            };
            // Loading a skill or listing the library changes nothing; it isn't an action.
            if out.as_ref().is_ok_and(|o| o.changed()) && !catalog.readonly(&call.function.name) {
                actions.push(format!("{}: {}", call.function.name, crate::text::truncate(&text, 120)));
                if call.function.name == crate::skills::MANAGE_TOOL
                    && let Ok(v) = serde_json::from_str::<Value>(&call.function.arguments)
                    && matches!(v.get("action").and_then(Value::as_str), Some("create" | "edit" | "patch"))
                    && let Some(name) = v.get("name").and_then(Value::as_str)
                    && !usage.skills_written.iter().any(|n| n == name)
                {
                    usage.skills_written.push(name.to_string());
                }
            }
            if call.function.name == crate::skills::MANAGE_TOOL
                && let Err(e) = &out
                && e.message.contains("per-patch growth cap")
            {
                actions.push(format!("{}: {}", call.function.name, crate::text::truncate(&e.message, 160)));
            }
            msgs.push(Message::tool(&call.id, text));
        }
    }
    usage.ms = started.elapsed().as_millis() as u64;
    Ok(Outcome { summary: "stopped at the step limit".into(), actions, usage })
}

/// Small persisted state: when the curator last ran, which sessions were reviewed.
pub fn state(paths: &Paths) -> Value {
    std::fs::read_to_string(paths.state_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}))
}

pub fn save_state(paths: &Paths, v: &Value) {
    let _ = crate::config::write_atomic(&paths.state_file(), v.to_string().as_bytes());
}

pub fn log_line(paths: &Paths, line: &str) {
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(paths.learn_log()) {
        let _ = writeln!(f, "{} {line}", crate::journal::now_ms());
    }
}

/// Start `construct learn --session <id>` detached, so it outlives us.
pub fn spawn_detached(session_id: &str) {
    use std::os::unix::process::CommandExt;
    let _ = std::process::Command::new(crate::sandbox::self_exe())
        .args(["learn", "--session", session_id])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn();
}

/// What a finished session deserves: nothing for a trivial exchange.
pub fn kind_for(user_turns: u32, tool_calls: u32) -> Option<Kind> {
    match (user_turns, tool_calls) {
        (0, _) => None,
        (1, t) if t < 3 => Some(Kind::Memory),
        (_, t) if t >= 3 => Some(Kind::Both),
        _ => Some(Kind::Memory),
    }
}

fn log_line_quiet(line: &str) {
    if let Ok(p) = Paths::resolve() {
        log_line(&p, line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_playbook_strategy_reads_a_playbook() {
        let dir = std::env::temp_dir().join(format!("construct-learn-prompt-{}", std::process::id()));
        let paths = Paths { home: dir.clone() };
        let memory = Store::new(&paths, &crate::config::MemoryConfig::default());
        let bullets = vec![playbook::Bullet { id: "g1".into(), text: "Run ./tools/test".into(), ..Default::default() }];
        std::fs::create_dir_all(memory.dir()).unwrap();
        std::fs::write(playbook::global_path(memory.dir()), serde_json::to_string(&bullets).unwrap()).unwrap();
        assert!(prompt_block(PLAYBOOK, &memory).contains("[g1] Run ./tools/test"));
        for other in [SKILLS, CORRECTIONS, WORKFLOW, SCRIPTS] {
            assert_eq!(prompt_block(other, &memory), "", "{other} must not show a playbook");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
