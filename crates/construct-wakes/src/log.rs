//! `kind = "log"`: wake when lines matching `match` (a regex) are written
//! to one log file.
//!
//! The design choice: every match from the first one for `debounce`
//! (default 5 s) is one event, carrying the count and the first and last few
//! lines, so 500 errors in a burst wake once. Log lines come from whatever
//! writes the log, so the event is always untrusted (fenced). The read
//! position is saved under `$CONSTRUCT_HOME` after every poll that read
//! something, so a restart neither re-alerts on lines already read nor
//! replays a large log (`tail.rs`).

use crate::fold::Lines;
use crate::paths::Watched;
use crate::tail::{Saved, Tail};
use crate::trigger::{event, poll_every};
use construct_core::config::WakeTriggerConfig;
use construct_core::wake::{SourceCtx, WakeEvent, WakeSource};
use regex::Regex;
use serde_json::json;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior};

const DEBOUNCE: Duration = Duration::from_secs(5);

pub struct LogSource;

impl WakeSource for LogSource {
    fn kinds(&self) -> &[&str] {
        &["log"]
    }

    fn start(
        &self,
        triggers: &[WakeTriggerConfig],
        ctx: &SourceCtx,
        tx: mpsc::UnboundedSender<WakeEvent>,
        cancel: watch::Receiver<bool>,
    ) -> anyhow::Result<Vec<JoinHandle<()>>> {
        let mut handles = Vec::new();
        for cfg in triggers {
            let name = &cfg.name;
            let pattern = cfg.pattern.as_deref().unwrap_or_default();
            let re = Regex::new(pattern).map_err(|e| anyhow::anyhow!("wakes[{name}].match: {e}"))?;
            let watched = Watched::resolve(cfg, ctx)?;
            let path = watched
                .single()
                .ok_or_else(|| anyhow::anyhow!("wakes[{name}]: a log trigger tails one file, not a glob"))?
                .to_path_buf();
            let every = poll_every(cfg)?;
            let window = cfg.debounce_duration(DEBOUNCE).map_err(anyhow::Error::msg)?;
            let saved = Saved::new(&ctx.paths.home, name, &path);
            let (mut tail, skipped) = Tail::open(watched.policy(), &path, saved.load());
            if let Some(why) = skipped {
                eprintln!("construct: wakes[{name}]: {}: {why}", path.display());
            }
            let shown = watched.show(&path);
            let (cfg, tx, mut cancel) = (cfg.clone(), tx.clone(), cancel.clone());
            handles.push(tokio::spawn(async move {
                let mut lines = Lines::default();
                let mut since: Option<Instant> = None;
                let mut kept = tail.cursor();
                let mut tick = tokio::time::interval(every);
                tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
                loop {
                    tokio::select! {
                        biased;
                        _ = cancel.changed() => if *cancel.borrow() { break },
                        _ = tick.tick() => {}
                    }
                    for l in tail.poll(watched.policy()) {
                        if re.is_match(&l) {
                            lines.push(&l);
                            since.get_or_insert_with(Instant::now);
                        }
                    }
                    if tail.cursor() != kept {
                        kept = tail.cursor();
                        if let Some(c) = kept {
                            saved.save(c);
                        }
                    }
                    if since.is_none_or(|t| t.elapsed() < window) {
                        continue;
                    }
                    since = None;
                    let n = lines.count();
                    let mut data = lines.take();
                    data["path"] = json!(shown);
                    let summary = format!("{}: {n} line(s) matching {:?} in {shown}", cfg.name, re.as_str());
                    if tx.send(event(&cfg, "log", false, summary, data)).is_err() {
                        break;
                    }
                }
            }));
        }
        Ok(handles)
    }
}
