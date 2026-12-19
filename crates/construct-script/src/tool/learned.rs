//! Learned tool scripts (#186): the project-kit directory the learner writes
//! through the validated install seam, probation for never-used tools, and
//! the stats/decisions seam backed by `stats.rs`.
//!
//! The design choice: installing validates with the same loader the hot
//! reload uses, keeps version/call history across reworks of the same name,
//! and retirement is an archive move (the reloader stops offering it at the
//! next boundary) plus a journaled note, so a bad learned tool cannot stay in
//! the catalog forever.

use super::live::status;
use super::stats::{Stats, write_installed};
use super::{Origin, ToolScripts, approved_dir, learned_dir, plain};
use crate::reload::FILE_MAX;
use construct_core::guard;
use construct_core::tools::LearnedTool;
use std::collections::BTreeSet;
use std::path::Path;

pub(crate) use super::stats::{Learned, Paths};
pub(crate) use super::stats::{learned_decisions, record_rejection};

/// Learning passes a never-called tool gets before retirement.
const UNUSED_LIMIT: u32 = 2;
/// The most learned tools one project keeps in the first request.
const TOOLS_MAX: usize = 4;

impl ToolScripts {
    /// Validate and install a learner-proposed tool script into `kit`.
    pub(crate) fn install_learned(
        &self,
        kit: &Path,
        name: &str,
        source: &str,
        covers: &[String],
    ) -> Result<(), String> {
        if !plain(name) {
            return Err(format!("{name:?} is not a tool name: letters, digits, _ or -, at most 64"));
        }
        if source.len() as u64 > FILE_MAX {
            return Err(format!("{} bytes, over the {FILE_MAX}-byte limit", source.len()));
        }
        if let Some(why) = guard::check(source) {
            return Err(why);
        }
        let g = self.lock();
        if g.library.dir().join(format!("{name}.js")).exists() || g.library.is_live(name) {
            return Err(format!("the operator already has a tool script named {name:?}"));
        }
        if approved_dir(kit).join(format!("{name}.js")).exists() {
            return Err(format!("this project already has an approved tool script named {name:?}"));
        }
        let existing = dir_names(kit);
        if !existing.iter().any(|n| n == name) && existing.len() >= TOOLS_MAX {
            return Err(format!(
                "this project already has {TOOLS_MAX} learned tools ({}); rework one by reusing its name",
                existing.join(", ")
            ));
        }
        let origin = Origin::learned(name, kit, &g.store);
        super::script::load(&origin, source, &g.limits, g.calls)?;
        let paths = Paths::new(kit, name);
        let dir = learned_dir(kit);
        std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        let tmp = dir.join(format!(".{name}.js.tmp"));
        std::fs::write(&tmp, source)
            .and_then(|()| std::fs::rename(&tmp, &paths.script))
            .map_err(|e| format!("write {}: {e}", paths.script.display()))?;
        write_installed(&paths.stats, source, covers)?;
        status(&format!("learned tool {name}: installed"));
        Ok(())
    }
}

fn info(name: String, paths: &Paths, stats: &Stats) -> LearnedTool {
    let source = std::fs::read_to_string(&paths.script).unwrap_or_default();
    LearnedTool {
        name,
        signatures: stats.signatures.clone(),
        version: stats.version.max(1),
        calls: stats.calls,
        successes: stats.successes,
        failures: stats.failures,
        retired: stats.retired || source.is_empty(),
        last_error: stats.last_error.clone(),
        source,
    }
}

/// Read the active and retired learned tools of `kit` for suppression and
/// the learner's revision context. Active tools carry their source; retired
/// ones only their stats and last error.
pub(crate) fn tool_infos(kit: &Path) -> Vec<LearnedTool> {
    let dir = learned_dir(kit);
    let mut names = BTreeSet::new();
    for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let Some(name) = entry.file_name().to_str().map(String::from) else { continue };
        for suffix in [".js", ".json"] {
            if let Some(stem) = name.strip_suffix(suffix)
                && plain(stem)
            {
                names.insert(stem.to_string());
            }
        }
    }
    names
        .into_iter()
        .map(|name| {
            let paths = Paths::new(kit, &name);
            let stats = Stats::load(&paths.stats);
            info(name, &paths, &stats)
        })
        .collect()
}

/// Advance probation: a learned tool that has never been called across
/// `UNUSED_LIMIT` learning passes is archived and returned as retired.
pub(crate) fn prune_unused(kit: &Path) -> Vec<LearnedTool> {
    let mut retired = Vec::new();
    for name in dir_names(kit) {
        let paths = Paths::new(kit, &name);
        let mut stats = Stats::load(&paths.stats);
        if stats.calls == 0 {
            stats.unused_passes = stats.unused_passes.saturating_add(1);
            if stats.unused_passes >= UNUSED_LIMIT && !stats.retired {
                let dest = paths.archive.join(format!("{name}-{}.js", construct_core::clock::now_nanos()));
                let moved = std::fs::create_dir_all(&paths.archive).and_then(|()| std::fs::rename(&paths.script, dest));
                match moved {
                    Ok(()) => {
                        stats.retired = true;
                        stats.last_error = Some(format!("unused after {UNUSED_LIMIT} learning passes"));
                        status(&format!("learned tool {name}: retired unused"));
                        stats.save(&paths.stats);
                        retired.push(info(name, &paths, &stats));
                    }
                    Err(e) => {
                        stats.last_error = Some(format!("unused archive failed: {e}"));
                    }
                }
            }
            stats.save(&paths.stats);
        } else if stats.unused_passes != 0 {
            stats.unused_passes = 0;
            stats.save(&paths.stats);
        }
    }
    retired
}

fn dir_names(kit: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(learned_dir(kit))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".js").map(String::from))
        .filter(|n| plain(n))
        .collect();
    names.sort();
    names
}
