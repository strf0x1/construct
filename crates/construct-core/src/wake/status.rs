//! Read-only snapshots of wakes and wake scripts for the TUI ambient rail and
//! the `wake.sock` `status` query (#517).
//!
//! The design choice: a snapshot is plain serializable data with a `run_count`
//! and an optional wall-clock `next_fire_at` (epoch milliseconds), so the UI
//! never reaches into a live registry or source task and first-frame drawing
//! never blocks on a socket or a lock held across an await.

use super::WakeFilter;
use crate::config::{WakeTriggerConfig, parse_duration};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn now_ms() -> u64 {
    super::now_ms()
}

/// One ephemeral, persistent or scripted wake, as the rail shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WakeSnapshot {
    pub id: String,
    pub label: String,
    pub run_count: u64,
    /// Unix epoch milliseconds of the next scheduled fire, if it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_fire_at: Option<u64>,
    pub paused: bool,
    /// Why the newest version of this wake script failed to load, if it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// What a holder of live wake state exposes to the rest of the harness.
pub trait WakeStatus: Send + Sync {
    fn snapshots(&self) -> Vec<WakeSnapshot>;
}

#[derive(Default)]
struct Entry {
    kind: String,
    every: Option<Duration>,
    run_count: u64,
    next_fire_at: Option<u64>,
}

#[derive(Default)]
struct Inner {
    wakes: BTreeMap<String, Entry>,
}

/// The watcher's persistent-`[[wakes]]` counters, shared by the bus, the
/// interval sources and the socket status reply. Cheap to clone.
#[derive(Clone, Default)]
pub struct WakeBoard {
    inner: Arc<Mutex<Inner>>,
}

impl WakeBoard {
    pub fn new(triggers: &[WakeTriggerConfig]) -> Self {
        let board = Self::default();
        for t in triggers {
            board.add(t);
        }
        board
    }

    /// Add a trigger (or refresh its schedule) without losing its count.
    pub fn add(&self, t: &WakeTriggerConfig) {
        let now = now_ms();
        let every = t.every_duration().ok().flatten();
        let interval = matches!(t.kind.as_str(), "timer" | "command");
        let next = if interval { every.map(|d| now.saturating_add(d.as_millis() as u64)) } else { None };
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let run_count = inner.wakes.get(&t.name).map_or(0, |e| e.run_count);
        inner.wakes.insert(t.name.clone(), Entry { kind: t.kind.clone(), every, run_count, next_fire_at: next });
    }

    /// One interval source tick (`timer` or `command`), whether or not it
    /// produced a wake event.
    pub fn source_tick(&self, trigger: &str) {
        let now = now_ms();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(e) = inner.wakes.get_mut(trigger) {
            e.run_count = e.run_count.saturating_add(1);
            if matches!(e.kind.as_str(), "timer" | "command") {
                e.next_fire_at = e.every.map(|d| now.saturating_add(d.as_millis() as u64));
            }
        }
    }

    /// One delivered wake batch for a non-interval trigger (`cli`, `file`,
    /// `log`, `webhook`); interval sources count their ticks instead.
    pub fn record_run(&self, trigger: &str) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(e) = inner.wakes.get_mut(trigger)
            && !matches!(e.kind.as_str(), "timer" | "command")
        {
            e.run_count = e.run_count.saturating_add(1);
        }
    }

    pub fn snapshots(&self) -> Vec<WakeSnapshot> {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner
            .wakes
            .iter()
            .map(|(name, e)| WakeSnapshot {
                id: name.clone(),
                label: name.clone(),
                run_count: e.run_count,
                next_fire_at: e.next_fire_at,
                paused: false,
                error: None,
            })
            .collect()
    }
}

impl WakeStatus for WakeBoard {
    fn snapshots(&self) -> Vec<WakeSnapshot> {
        WakeBoard::snapshots(self)
    }
}

/// What the watcher's socket answers for a `status` query.
#[derive(Clone, Default)]
pub struct WatcherStatus {
    board: WakeBoard,
    filters: Vec<Arc<dyn WakeFilter>>,
}

impl WatcherStatus {
    pub fn new(board: WakeBoard, filters: Vec<Arc<dyn WakeFilter>>) -> Self {
        Self { board, filters }
    }

    /// Persistent `[[wakes]]` and the filter-provided wake scripts.
    pub fn reply(&self) -> (Vec<WakeSnapshot>, Vec<WakeSnapshot>) {
        let mut wakes = self.board.snapshots();
        let mut scripts = Vec::new();
        for f in &self.filters {
            scripts.extend(f.snapshots());
        }
        scripts.sort_by(|a, b| a.id.cmp(&b.id));
        scripts.dedup_by(|a, b| a.id == b.id);
        wakes.sort_by(|a, b| a.id.cmp(&b.id));
        (wakes, scripts)
    }
}

/// Parse a trigger's `every` for a caller that only has the config.
pub fn every(t: &WakeTriggerConfig) -> Option<Duration> {
    t.every.as_deref().and_then(|raw| parse_duration(raw).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timer(name: &str, every: &str) -> WakeTriggerConfig {
        WakeTriggerConfig { name: name.into(), kind: "timer".into(), every: Some(every.into()), ..Default::default() }
    }

    #[test]
    fn a_board_counts_ticks_and_batches_and_exposes_a_next_fire() {
        let board = WakeBoard::new(&[
            timer("tick", "30s"),
            WakeTriggerConfig { name: "alert".into(), kind: "cli".into(), ..Default::default() },
        ]);
        let first = board.snapshots();
        assert_eq!(first.len(), 2);
        assert_eq!(
            first[0],
            WakeSnapshot {
                id: "alert".into(),
                label: "alert".into(),
                run_count: 0,
                next_fire_at: None,
                paused: false,
                error: None,
            }
        );
        assert!(first[1].next_fire_at.is_some(), "a timer knows its next tick");
        board.source_tick("tick");
        board.record_run("tick");
        board.record_run("alert");
        let second = board.snapshots();
        assert_eq!(second[0].run_count, 1);
        assert_eq!(second[1].run_count, 1, "a source tick is not double-counted by the batch");
    }

    #[test]
    fn a_script_filter_contributes_its_snapshots() {
        struct One;
        #[async_trait::async_trait]
        impl WakeFilter for One {
            async fn filter(&self, e: super::super::WakeEvent) -> super::super::FilterDecision {
                super::super::FilterDecision::pass(e)
            }
            fn snapshots(&self) -> Vec<WakeSnapshot> {
                vec![WakeSnapshot {
                    id: "gate".into(),
                    label: "gate".into(),
                    run_count: 3,
                    next_fire_at: None,
                    paused: false,
                    error: None,
                }]
            }
        }
        let status = WatcherStatus::new(WakeBoard::new(&[]), vec![Arc::new(One)]);
        let (wakes, scripts) = status.reply();
        assert!(wakes.is_empty());
        assert_eq!(scripts.len(), 1);
        assert_eq!(scripts[0].run_count, 3);
    }
}
