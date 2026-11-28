//! `kind = "file"`: wake when the files a trigger covers are created,
//! modified or removed.
//!
//! The design choice: changes are folded until the paths have been quiet
//! for `debounce` (default 500 ms), so an editor's save (a temp file, a
//! rename, a chmod) or a `git checkout` is one wake naming what changed,
//! not one per step. A burst that never goes quiet is sent anyway after ten
//! debounce windows, so a file rewritten every second still wakes.

use crate::fold::Changes;
use crate::paths::Watched;
use crate::trigger::{event, poll_every};
use construct_core::config::WakeTriggerConfig;
use construct_core::wake::{SourceCtx, WakeEvent, WakeSource};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior};

const DEBOUNCE: Duration = Duration::from_millis(500);

pub struct FileSource;

impl WakeSource for FileSource {
    fn kinds(&self) -> &[&str] {
        &["file"]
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
            let watched = Watched::resolve(cfg, ctx)?;
            let every = poll_every(cfg)?;
            let quiet = cfg.debounce_duration(DEBOUNCE).map_err(anyhow::Error::msg)?;
            let (cfg, tx, mut cancel) = (cfg.clone(), tx.clone(), cancel.clone());
            handles.push(tokio::spawn(async move {
                let mut seen = watched.scan();
                let mut pending = Changes::default();
                let mut burst: Option<(Instant, Instant)> = None; // (first, last) change
                let mut tick = tokio::time::interval(every.min(quiet.max(Duration::from_millis(50))));
                tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
                loop {
                    tokio::select! {
                        biased;
                        _ = cancel.changed() => if *cancel.borrow() { break },
                        _ = tick.tick() => {}
                    }
                    let now = watched.scan();
                    let changed = Changes::between(&seen, &now);
                    seen = now;
                    let at = Instant::now();
                    if !changed.is_empty() {
                        pending.merge(changed);
                        burst = Some((burst.map_or(at, |b| b.0), at));
                    }
                    let Some((first, last)) = burst else { continue };
                    if at.duration_since(last) < quiet && at.duration_since(first) < quiet * 10 {
                        continue;
                    }
                    burst = None;
                    if pending.is_empty() {
                        continue; // what changed changed back
                    }
                    let (summary, data) = pending.take(&|p| watched.show(p));
                    let trusted = !cfg.is_untrusted();
                    if tx.send(event(&cfg, "file", trusted, format!("{}: {summary}", cfg.name), data)).is_err() {
                        break;
                    }
                }
            }));
        }
        Ok(handles)
    }
}
