//! Per-learned-tool metadata sidecar (#186): paths, versioned usage and
//! failure stats, archival retirement, and remembered rejected proposals.

use crate::tool::learned_dir;
use construct_core::home::write_atomic;
use construct_core::lock::MutexRecover;
use construct_core::tools::LearnedDecision;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Consecutive failures before a learned tool is archived for rework.
pub(crate) const FAIL_LIMIT: u32 = 3;
/// Rejected/empty proposal decisions, beside the learned tool sidecars.
const DECISIONS: &str = ".decisions.json";

/// Where a learned script and its stats live in the project kit.
#[derive(Debug, Clone)]
pub(crate) struct Paths {
    pub script: PathBuf,
    pub stats: PathBuf,
    pub archive: PathBuf,
}

impl Paths {
    pub fn new(kit: &Path, name: &str) -> Self {
        let dir = learned_dir(kit);
        Self {
            script: dir.join(format!("{name}.js")),
            stats: dir.join(format!("{name}.json")),
            archive: dir.join(".archive"),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Stats {
    pub(super) version: u32,
    pub(super) calls: u64,
    pub(super) successes: u64,
    pub(super) failures: u64,
    pub(super) retired: bool,
    pub(super) unused_passes: u32,
    pub(super) signatures: Vec<String>,
    pub(super) source_hash: String,
    pub(super) last_error: Option<String>,
}

impl Stats {
    pub(super) fn load(path: &Path) -> Self {
        let v: Value =
            std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Self {
            version: v["version"].as_u64().unwrap_or(1).max(1) as u32,
            calls: v["calls"].as_u64().unwrap_or(0),
            successes: v["successes"].as_u64().unwrap_or(0),
            failures: v["failures"].as_u64().unwrap_or(0),
            retired: v["retired"].as_bool().unwrap_or(false),
            unused_passes: v["unused_passes"].as_u64().unwrap_or(0) as u32,
            signatures: v["signatures"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s.as_str().map(String::from))
                .collect(),
            source_hash: v["source_hash"].as_str().unwrap_or_default().to_string(),
            last_error: v["last_error"].as_str().map(String::from),
        }
    }

    pub(super) fn json(&self) -> Value {
        json!({
            "version": self.version,
            "calls": self.calls,
            "successes": self.successes,
            "failures": self.failures,
            "retired": self.retired,
            "unused_passes": self.unused_passes,
            "signatures": self.signatures,
            "source_hash": self.source_hash,
            "last_error": self.last_error,
        })
    }

    pub(super) fn save(&self, path: &Path) {
        let _ = write_atomic(path, serde_json::to_string_pretty(&self.json()).unwrap_or_default().as_bytes());
    }
}

fn source_hash(source: &str) -> String {
    let mut h = 0xcbf29ce484222325u64;
    for b in source.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

/// One learned tool's stats and retirement action, shared by its clones.
pub(crate) struct Learned {
    name: String,
    paths: Paths,
    stats: Mutex<Stats>,
}

impl Learned {
    pub fn open(name: &str, paths: Paths) -> Arc<Self> {
        let stats = Stats::load(&paths.stats);
        Arc::new(Self { name: name.to_string(), paths, stats: Mutex::new(stats) })
    }

    /// Record one finished call (success resets the consecutive-failure
    /// counter); returns the note detail when this call retired the tool.
    pub fn record(&self, ok: bool, error: Option<&str>) -> Option<String> {
        let mut s = self.stats.lock_recover();
        s.calls += 1;
        s.unused_passes = 0;
        if ok {
            s.successes += 1;
            s.failures = 0;
            s.last_error = None;
        } else {
            s.failures += 1;
            s.last_error = error.map(|e| crate::bridge::cap(e, 300));
        }
        let retire = !ok && !s.retired && s.failures >= u64::from(FAIL_LIMIT);
        if retire {
            s.retired = true;
        }
        let detail = retire.then(|| {
            let dest = self.paths.archive.join(format!("{}-{}.js", self.name, construct_core::clock::now_nanos()));
            let moved =
                std::fs::create_dir_all(&self.paths.archive).and_then(|()| std::fs::rename(&self.paths.script, dest));
            match moved {
                Ok(()) => {
                    format!("learned tool {} failed {} times in a row; archived for rework", self.name, s.failures)
                }
                Err(e) => {
                    format!("learned tool {} failed {} times in a row; archive failed: {e}", self.name, s.failures)
                }
            }
        });
        s.save(&self.paths.stats);
        detail
    }
}

/// Record a new installed version: preserve call history for a rework of the
/// same name, bumping the version and clearing the consecutive-failure state.
pub(crate) fn write_installed(path: &Path, source: &str, covers: &[String]) -> Result<(), String> {
    let mut stats = Stats::load(path);
    let hash = source_hash(source);
    let fresh = stats.source_hash.is_empty() || stats.source_hash != hash || stats.retired;
    if fresh && !stats.source_hash.is_empty() {
        stats.version = stats.version.saturating_add(1);
    }
    if fresh {
        stats.failures = 0;
        stats.retired = false;
        stats.last_error = None;
    }
    stats.unused_passes = 0;
    stats.source_hash = hash;
    if !covers.is_empty() {
        stats.signatures = covers.to_vec();
    }
    write_atomic(path, serde_json::to_string_pretty(&stats.json()).unwrap_or_default().as_bytes())
        .map_err(|e| e.to_string())
}

fn decisions_path(kit: &Path) -> PathBuf {
    learned_dir(kit).join(DECISIONS)
}

/// Remembered rejected/empty script proposals for `kit`, by family.
pub(crate) fn learned_decisions(kit: &Path) -> BTreeMap<String, LearnedDecision> {
    let v: Value = std::fs::read_to_string(decisions_path(kit))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    v.as_object()
        .into_iter()
        .flatten()
        .map(|(family, d)| {
            (
                family.clone(),
                LearnedDecision {
                    occurrences: d["occurrences"].as_u64().unwrap_or(0) as usize,
                    sessions: d["sessions"].as_u64().unwrap_or(0) as usize,
                },
            )
        })
        .collect()
}

/// Remember a rejected/empty proposal for `family`.
pub(crate) fn record_rejection(kit: &Path, family: &str, decision: &LearnedDecision) -> Result<(), String> {
    let mut map = learned_decisions(kit);
    map.insert(family.to_string(), decision.clone());
    let obj: Map<String, Value> =
        map.into_iter().map(|(k, d)| (k, json!({ "occurrences": d.occurrences, "sessions": d.sessions }))).collect();
    write_atomic(&decisions_path(kit), serde_json::to_string_pretty(&Value::Object(obj)).unwrap_or_default().as_bytes())
        .map_err(|e| e.to_string())
}
