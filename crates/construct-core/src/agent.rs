//! The agent loop. One user turn: route, stream the model, run the tools it
//! asks for (read-only ones in parallel), repeat until it answers in text.
//! Everything the UI sees arrives as an `Event`, so the TUI, the headless
//! runner and the tests observe the same thing, journaled on the way out.

mod compaction;
mod deck;
mod dedup;
mod groups;
mod learn;
mod limits;
mod loop_guard;
mod mcp;
mod nudge;
mod pictures;
mod prefix;
mod request;
mod restore;
mod salvage;
mod silence;
mod tool_ids;
mod tools;
mod user_turn;
mod view;
mod wake;
mod workspace_diff;

use crate::compact::{self, Reason};
use crate::config::{Config, Paths};
use crate::journal::{self, notes::Coalescer};
use crate::llm::{self, Delta, Message, Usage};
use crate::manifest::Manifest;
use crate::tools::{Catalog, Ctx, ENABLE_TOOLS, Group, ToolSources};
use anyhow::Result;
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::{mpsc, watch};

pub use {
    crate::event::{Event, Events},
    restore::Options,
};

pub struct Agent {
    cfg: Config,
    paths: Paths,
    client: llm::Client,
    sources: ToolSources,
    jobs: crate::jobs::Jobs,
    wakes: crate::wake::Inbox,
    perms: Arc<crate::permission::Perms>,
    boundary: Option<Arc<dyn crate::tools::boundary::BoundaryHost>>,
    ctx: Arc<Ctx>,
    catalog: Arc<Catalog>,
    mcp: Arc<crate::mcp::Manager>,
    mcp_reload: mcp::McpReload,
    manifest: Manifest,
    context: Box<dyn crate::context::Context>,
    groups: BTreeSet<Group>,
    /// The default complete tool surface, serialized once before request one
    /// and rebuilt only after an explicit turn-boundary catalog reload.
    tool_surface: groups::ToolSurface,
    journal: Arc<journal::Writer>,
    /// Image bytes tool results carry, by hash (ADR 0085).
    blobs: crate::blobs::Blobs,
    /// Journaled before there was a UI to send them to; sent at the first turn.
    unsent: Vec<Event>,
    usage: Usage,
    last_prompt_tokens: u64,
    /// When this agent last sent a model request; a compaction fork reuses
    /// the live prefix only while the provider cache is still warm.
    last_request_at: Option<Instant>,
    /// The window a provider stated when it rejected a prompt, if smaller than configured.
    window_seen: Option<u64>,
    /// What the main loop asks for (`/effort`); `Default` is the provider's.
    effort: crate::config::Effort,
    /// Request bytes per prompt token, as the compaction planner sizes candidates.
    bytes_per_token: f64,
    learn: learn::Progress,
    cancel_tx: watch::Sender<bool>,
    /// What the provider client recorded without failing, until the model call ends.
    notes: Coalescer,
    /// Tracks what invalidated the prompt prefix between consecutive model calls.
    prefix: prefix::Tracker,
}

impl Agent {
    /// Pre-connect to the model endpoint in the background.
    pub fn warm(&self) {
        self.client.warm();
    }

    /// End of run: close the MCP servers so each drains a pending
    /// `notifications/cancelled` and exits before the process does. The sandbox
    /// helper would otherwise sweep a server that has not read it yet.
    pub async fn stop_mcp(&self) {
        self.mcp.shutdown().await;
    }

    /// Switch to `id` for the next request: its catalog entry's window, cap
    /// and endpoint replace the last model's, or the defaults if it has no
    /// entry. A new endpoint or key means a new client; a key that doesn't
    /// resolve leaves the old model in place.
    pub fn set_model(&mut self, id: &str, tx: &Events) -> Result<()> {
        let mut cfg = self.cfg.clone();
        cfg.select_model(id)?;
        let ep = cfg.endpoint();
        if ep != self.cfg.endpoint() {
            self.client = llm::Client::new(&ep, ep.require(ep.key())?)?;
            self.client.warm();
        }
        self.cfg = cfg;
        // A limit a provider stated about the last model says nothing of this one.
        self.window_seen = None;
        self.manifest = Manifest::new(&self.cfg, self.catalog.names());
        self.journal.emit(self.model_switch(), tx);
        Ok(())
    }

    fn cancelled(&self) -> bool {
        *self.cancel_tx.borrow()
    }

    /// One turn. `user` is what the user submitted; `None` is a turn that job
    /// completions or wake events start (`wake`), which has no user message to
    /// route or answer.
    /// The caller has already cleared or kept the cancel flag (`rearm`).
    async fn run_turn(&mut self, user: Option<user_turn::UserTurn<'_>>, tx: &Events) -> Result<()> {
        let started = Instant::now();
        self.tools_turn_began(tx);
        self.perms.set_sink(self.journal.clone(), tx.clone());
        self.perms.begin_turn(user.as_ref().map(|u| u.text), self.ctx.cwd());
        for ev in std::mem::take(&mut self.unsent) {
            let _ = tx.send(ev);
        }
        self.journal.emit(Event::TurnStart, tx);
        if self.learn.user_turns() == 0 {
            self.journal.emit(Event::Manifest(self.manifest.clone()), tx);
        }
        self.reload_mcp(tx).await;
        if let Some(user) = user {
            self.activate_recovered();
            self.begin_user_turn(user, tx).await;
        }
        self.deliver_wakes(tx);
        self.initialize_tool_surface(tx).await;

        let mut steps = 0u32;
        let mut turn_usage = Usage::default();
        let mut interrupted = false;
        // One forced cut and resend per step when the provider says the
        // prompt is too long; a second rejection ends the turn.
        let (mut overflowed, mut nudges, mut guard, mut silence) =
            (false, nudge::State::default(), loop_guard::Guard::default(), silence::Guard::default());
        loop {
            if self.cancelled() {
                interrupted = true;
                break;
            }
            if steps >= self.cfg.max_steps {
                self.journal.emit(Event::Error { message: format!("stopped after {steps} steps (max_steps)") }, tx);
                break;
            }
            let defs = self.tool_defs();
            // A late boundary decision rides in before this request, whether
            // it arrived mid-turn or between turns (ADR 0004 §6).
            self.deliver_boundary(tx);
            if !overflowed {
                self.compact(defs.as_ref(), Reason::Threshold, tx).await;
            }
            steps += 1;
            let body = self.body(self.context.messages(), defs.as_ref());
            let (bytes, pictured) = (body.len() as u64, self.image_tokens(self.context.messages()));
            let max_tokens = request::sent_max_tokens(&body);
            self.last_request_at = Some(Instant::now());
            let completion = match self.step(body, defs.as_ref(), tx).await {
                Ok(Some(mut c)) => {
                    self.price(&self.cfg.model, &mut c.usage);
                    c
                }
                Ok(None) => {
                    interrupted = true;
                    break;
                }
                Err(e) if !overflowed && compact::is_overflow(&format!("{e:#}")) => {
                    // Recovered, not an error: the `compacted` event records it.
                    let e = format!("{e:#}");
                    if let Some(t) = compact::overflow_tokens(&e) {
                        self.measure(bytes, t.saturating_sub(pictured));
                    }
                    if let Some(w) = compact::overflow_limit(&e).filter(|&w| w < self.cfg_context_window()) {
                        self.window_seen = Some(w);
                    }
                    overflowed = true;
                    steps -= 1;
                    if !self.compact(defs.as_ref(), Reason::Overflow, tx).await {
                        break;
                    }
                    continue;
                }
                Err(e) => {
                    self.journal.emit(Event::Error { message: format!("{e:#}") }, tx);
                    break;
                }
            };
            overflowed = false;
            let mut completion = completion;
            self.salvage_tool_calls(&mut completion.message, tx);
            completion.message.restore_markup();
            self.normalize_tool_ids(&mut completion.message);
            self.account(&completion.usage, (bytes, pictured), &mut turn_usage, tx);
            self.push(completion.message.clone(), tx);
            let calls = &completion.message.tool_calls;
            if !calls.is_empty() {
                nudges.observe_tools(&self.run_tools(calls, tx).await);
            }
            // A text round resets the loop guard; one that is not an answer is nudged.
            if !self.guard_loop(&mut guard, calls, tx)
                || (calls.is_empty() && !self.nudge(&completion, &mut nudges, max_tokens, tx))
            {
                break;
            }
            self.guard_silence(&mut silence, &completion.message, tx);
        }
        self.notes.flush_suppressed(&self.journal, tx);
        self.journal.emit(
            Event::TurnEnd {
                steps,
                prompt: turn_usage.prompt_tokens,
                completion: turn_usage.completion_tokens,
                ms: started.elapsed().as_millis() as u64,
                interrupted,
                cached: turn_usage.cached_tokens,
                cost: turn_usage.cost,
            },
            tx,
        );
        Ok(())
    }

    /// Append a message to the conversation, journaled.
    fn push(&mut self, m: Message, tx: &Events) {
        self.journal.emit(Event::for_message(m.clone()), tx);
        self.context.push(m);
    }

    /// One model call. Returns None when interrupted.
    async fn step(&mut self, body: Vec<u8>, defs: &[Value], tx: &Events) -> Result<Option<llm::Completion>> {
        self.observe_prefix(defs);
        let (dtx, mut drx) = mpsc::unbounded_channel::<Delta>();
        self.journal.emit(self.request_event(&body, defs), tx);
        let out = {
            let fut = self.client.stream_body(self.blobs.inline(body), Some(&dtx), &mut self.notes);
            tokio::pin!(fut);
            let mut cancel = self.ctx.cancel_signal();
            loop {
                tokio::select! {
                    biased;
                    d = drx.recv() => if let Some(d) = d { forward(d, tx) },
                    r = &mut fut => {
                        while let Ok(d) = drx.try_recv() { forward(d, tx) }
                        break r.map(Some);
                    }
                    _ = cancel.changed() => if *cancel.borrow() { break Ok(None) },
                }
            }
        };
        // Whether the call succeeded, failed or was cut short, what it
        // recorded on the way is one row per kind.
        self.notes.flush(&self.journal, tx);
        out
    }
}

fn forward(d: Delta, tx: &Events) {
    let _ = tx.send(match d {
        Delta::Text(t) => Event::Text { text: t },
        Delta::Reasoning(t) => Event::Reasoning { text: t },
        Delta::ToolStarted { name, .. } => Event::ToolPending { name },
        Delta::Opened => Event::Opened,
    });
}

/// The tool names the system prompt uses, from those the sandbox's prose
/// uses (`tools::policy_tools`).
fn prompt_names(named: &crate::permission::PolicyTools) -> crate::prompt::ToolNames {
    crate::prompt::ToolNames {
        shell: named.shell,
        grep: crate::tools::grep::Grep::NAME,
        skill_view: named.skill_view,
        skill_manage: named.skill_manage,
        peer: named.peer,
        edit: named.edit,
    }
}
