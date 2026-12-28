//! Session-learning orchestration owned by `Agent`: live in-process passes
//! triggered by turn/tool-call counters (or `/learn`), interactive exit/switch
//! handoff for any unreviewed tail, and non-interactive detached handoff.
//!
//! The one design choice a reader must know: interactive and non-interactive
//! exit handoffs differ on `reviewed_seq`. An interactive session anchors its
//! review watermark at open/resume and after each live pass so exiting hands
//! only the unreviewed tail to `construct learn`; a headless or ACP run leaves
//! `reviewed_seq` alone so debounced multi-turn `-c` chains review all
//! unreviewed turns together.

use super::{Agent, Event, Events};
use crate::config::{Config, LearnConfig, Paths};
use crate::learn::{self, Stretch};
use crate::llm::Message;
use crate::tools::ToolSources;
use anyhow::Result;
use std::sync::{Arc, Mutex};

/// Per-session learning counters and live-review watermark.
pub(super) struct Progress {
    user_turns: u32,
    tool_calls: u32,
    turns_since_memory: u32,
    tool_calls_since_skill: u32,
    reviewed_messages: usize,
    reviewed_seq: i64,
    failed: Failed,
}

/// Where the log had been reviewed up to: a message count and a journal seq.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Mark {
    messages: usize,
    seq: i64,
}

/// The start of the earliest stretch whose live pass failed, set by the pass
/// and taken back into the next review, so a failure never counts as reviewed
/// (ADR 0106).
#[derive(Clone, Default)]
struct Failed(Arc<Mutex<Option<Mark>>>);

impl Failed {
    #[expect(clippy::unwrap_used, reason = "poisoned lock: no holder can panic")]
    fn note(&self, start: Mark) {
        let mut at = self.0.lock().unwrap();
        *at = Some(at.map_or(start, |m| m.min(start)));
    }

    #[expect(clippy::unwrap_used, reason = "poisoned lock: no holder can panic")]
    fn get(&self) -> Option<Mark> {
        *self.0.lock().unwrap()
    }

    #[expect(clippy::unwrap_used, reason = "poisoned lock: no holder can panic")]
    fn clear(&self) {
        *self.0.lock().unwrap() = None;
    }
}

impl Progress {
    pub(super) fn new(user_turns: u32, tool_calls: u32, reviewed_messages: usize, reviewed_seq: i64) -> Self {
        Self {
            user_turns,
            tool_calls,
            turns_since_memory: 0,
            tool_calls_since_skill: 0,
            reviewed_messages,
            reviewed_seq,
            failed: Failed::default(),
        }
    }

    /// Where the next review starts: the watermark, or the start of a failed
    /// stretch before it.
    fn unreviewed_from(&self) -> Mark {
        let mark = Mark { messages: self.reviewed_messages, seq: self.reviewed_seq };
        self.failed.get().map_or(mark, |f| f.min(mark))
    }

    pub(super) fn on_user_turn(&mut self) {
        self.user_turns += 1;
        self.turns_since_memory += 1;
    }

    pub(super) fn on_tool_call(&mut self) {
        self.tool_calls += 1;
        self.tool_calls_since_skill += 1;
    }

    pub(super) fn user_turns(&self) -> u32 {
        self.user_turns
    }

    fn live_kind(&self, cfg: &LearnConfig, force: bool) -> Option<learn::Kind> {
        let mem = self.turns_since_memory >= cfg.memory_every_turns;
        let skill = self.tool_calls_since_skill >= cfg.skill_every_tool_calls;
        match (mem || force, skill || force) {
            (true, true) => Some(learn::Kind::Both),
            (true, false) => Some(learn::Kind::Memory),
            (false, true) => Some(learn::Kind::Skills),
            (false, false) => None,
        }
    }

    /// Snapshot the unreviewed log tail for a live pass and advance the
    /// watermark if the counters (or `force`) say it is time to learn.
    fn take_live(
        &mut self,
        cfg: &LearnConfig,
        force: bool,
        log: &[Message],
        last_seq: i64,
    ) -> Option<(learn::Kind, Mark, Stretch)> {
        let kind = self.live_kind(cfg, force)?;
        let start = self.unreviewed_from();
        let slice = log.get(start.messages..).filter(|s| !s.is_empty())?.to_vec();
        self.failed.clear();
        self.turns_since_memory = 0;
        self.tool_calls_since_skill = 0;
        self.reviewed_messages = log.len();
        self.reviewed_seq = last_seq;
        Some((kind, start, Stretch::new(log, slice)))
    }

    /// Return the watermark seq to record before spawning a detached learner
    /// when the unreviewed tail earned a review.
    fn finish_handoff(&self, log: &[Message]) -> Option<i64> {
        let from = self.unreviewed_from();
        let tail = log.get(from.messages..).filter(|t| !t.is_empty())?;
        let users = tail.iter().filter(|m| m.role == "user").count() as u32;
        let calls = tail.iter().map(|m| m.tool_calls.len() as u32).sum();
        learn::kind_for(users, calls).map(|_| from.seq)
    }

    fn should_spawn_detached(&self, cfg: &LearnConfig) -> bool {
        if cfg.strategy == learn::SCRIPTS && !cfg.script_tools {
            return false;
        }
        learn::kind_for(self.user_turns, self.tool_calls).is_some()
    }
}

impl Agent {
    /// Run a background in-process learning pass if the counters reached a
    /// threshold (or `force` is set by `/learn`). Emits `Event::Learn` updates
    /// on `tx`, which should belong to this session so late results cannot land
    /// in a different conversation.
    pub fn maybe_learn(&mut self, tx: &Events, force: bool) {
        if !self.cfg.learn.enabled && !force {
            return;
        }
        let upto = self.journal.last_seq();
        let Some((kind, start, stretch)) = self.learn.take_live(&self.cfg.learn, force, self.context.log(), upto)
        else {
            return;
        };
        let pass = LivePass {
            cfg: self.cfg.clone(),
            paths: self.paths.clone(),
            tx: tx.clone(),
            id: self.journal.session.clone(),
            upto,
            start,
            failed: self.learn.failed.clone(),
            kind,
            force,
            stretch,
            sources: self.sources.clone(),
        };
        tokio::spawn(async move {
            run_live(pass).await;
        });
    }

    /// Hand any unreviewed tail of an interactive session to a detached
    /// `construct learn` process when switching sessions or exiting.
    pub fn finish_learning(&self) {
        if !self.cfg.learn.enabled {
            return;
        }
        if let Some(seq) = self.learn.finish_handoff(self.context.log()) {
            save_reviewed_seq(&self.paths, &self.journal.session, seq);
            learn::spawn_detached(&self.journal.session);
        }
    }

    /// Spawn a detached `construct learn` process when a non-interactive
    /// session earned a review, leaving `reviewed_seq` untouched for debounced
    /// multi-turn continuations.
    pub fn spawn_detached_learning(&self) {
        if !self.cfg.learn.enabled {
            return;
        }
        if self.learn.should_spawn_detached(&self.cfg.learn) {
            learn::spawn_detached(&self.journal.session);
        }
    }
}

fn save_reviewed_seq(paths: &Paths, session: &str, seq: i64) {
    let mut st = learn::state(paths);
    st["reviewed_seq"][session] = serde_json::json!(seq);
    learn::save_state(paths, &st);
}

struct LivePass {
    cfg: Config,
    paths: Paths,
    tx: Events,
    id: String,
    upto: i64,
    start: Mark,
    failed: Failed,
    kind: learn::Kind,
    force: bool,
    stretch: Stretch,
    sources: ToolSources,
}

async fn run_live(pass: LivePass) {
    let _ = pass.tx.send(Event::Learn { status: "learning from this session".into() });
    let status = match review_live(&pass).await {
        Ok(status) => {
            save_reviewed_seq(&pass.paths, &pass.id, pass.upto);
            status
        }
        Err(e) => {
            learn::log_line(&pass.paths, &format!("session {} (live): failed: {e:#}", pass.id));
            pass.failed.note(pass.start);
            format!("learning failed: {e}")
        }
    };
    let _ = pass.tx.send(Event::Learn { status });
}

/// The pass itself; returns what the user is told.
async fn review_live(pass: &LivePass) -> Result<String> {
    let LivePass { cfg, paths, id, kind, force, stretch, sources, .. } = pass;
    let log = |o: &learn::Outcome| {
        learn::log_line(paths, &format!("session {id} (live): {} | {}", o.summary, o.actions.join("; ")));
    };
    if let Some(r) = learn::distill(cfg, paths, id, stretch, sources).await {
        let o = r?;
        learn::record_usage(paths, &std::env::current_dir().unwrap_or_default(), id, &o.usage);
        log(&o);
        return Ok(if o.actions.is_empty() { "learned nothing new".into() } else { o.summary });
    }
    let gate = learn::gate(cfg, &stretch.messages).await;
    learn::log_line(paths, &format!("session {id} (live): gate {} {} -> {:?}", gate.source, gate.note, gate.kind));
    // The counters said "time to look"; the gate says whether there's anything to see.
    let (o, nothing) = match (gate.kind, *force) {
        (None, false) if cfg.learn.script_tools => {
            (learn::scripts_only(cfg, paths, stretch, sources).await?, "nothing new to learn")
        }
        (None, false) => return Ok("nothing new to learn".into()),
        (gated, _) => {
            (learn::review(cfg, paths, id, stretch, gated.unwrap_or(*kind), sources).await?, "learned nothing new")
        }
    };
    learn::record_usage(paths, &std::env::current_dir().unwrap_or_default(), id, &o.usage);
    log(&o);
    if o.actions.is_empty() {
        return Ok(nothing.into());
    }
    let what: Vec<&str> = o.actions.iter().map(|a| a.split(':').next().unwrap_or("")).collect();
    Ok(format!("learned: {}", what.join(", ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_kind_tracks_memory_and_skill_thresholds_and_resets() {
        let cfg = LearnConfig { memory_every_turns: 2, skill_every_tool_calls: 3, ..LearnConfig::default() };
        let mut p = Progress::new(0, 0, 1, 2);
        let log = vec![Message::system("sys"), Message::user("u1"), Message::user("u2")];
        assert_eq!(p.live_kind(&cfg, false), None);
        assert_eq!(p.live_kind(&cfg, true), Some(learn::Kind::Both));

        p.on_user_turn();
        assert_eq!(p.live_kind(&cfg, false), None);
        p.on_user_turn();
        assert_eq!(p.live_kind(&cfg, false), Some(learn::Kind::Memory));

        for _ in 0..3 {
            p.on_tool_call();
        }
        assert_eq!(p.live_kind(&cfg, false), Some(learn::Kind::Both));
        assert_eq!(p.finish_handoff(&log), Some(2));

        let (kind, start, stretch) = p.take_live(&cfg, false, &log, 12).expect("thresholds reached");
        assert_eq!(kind, learn::Kind::Both);
        assert_eq!((start, stretch.messages.len()), (Mark { messages: 1, seq: 2 }, 2));
        assert_eq!(p.live_kind(&cfg, false), None);
        assert_eq!(p.finish_handoff(&log), None);
        assert_eq!(p.user_turns(), 2);
        assert_eq!(p.tool_calls, 3);

        for _ in 0..3 {
            p.on_tool_call();
        }
        assert_eq!(p.live_kind(&cfg, false), Some(learn::Kind::Skills));
    }

    #[test]
    fn a_failed_stretch_is_reviewed_again_live_and_at_exit() {
        let cfg = LearnConfig { memory_every_turns: 1, ..LearnConfig::default() };
        let mut p = Progress::new(0, 0, 1, 2);
        let mut log = vec![Message::system("sys"), Message::user("upgrade the peers")];
        p.on_user_turn();
        let (_, start, _) = p.take_live(&cfg, false, &log, 12).expect("threshold reached");
        assert_eq!(p.finish_handoff(&log), None, "in review");
        p.failed.note(start);
        assert_eq!(p.finish_handoff(&log), Some(2), "exit hands the failed stretch to `construct learn`");

        log.push(Message::user("and restart them"));
        p.on_user_turn();
        let (_, again, stretch) = p.take_live(&cfg, false, &log, 20).expect("threshold reached");
        assert_eq!((again, stretch.messages.len()), (start, 2), "the failed stretch and the new turn");
        assert_eq!(p.finish_handoff(&log), None, "taken once, not for ever");
    }
}
