//! One catalog's live view of the operator's tool scripts, its project's
//! approved copies, and its project's learned tools (#417, #186), plus the
//! status lines and notes a reload reports.
//!
//! The design choice: reload happens only at a turn's start, each library
//! keeps its last good version, and the operator's name wins over a
//! project's approved copy, which wins over a learned tool.

use super::{NOTE_CLASS, Origin, RELOAD_FAILED, ToolScripts, approved_dir, learned_dir, load};
use crate::reload::{Change, Library};
use construct_core::lock::MutexRecover;
use construct_core::tools::Tool;
use construct_core::tools::live::{LiveTools, Note, Refreshed};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

impl ToolScripts {
    /// A catalog's live view of this source, scoped to `kit` when in a project.
    pub(crate) fn live_view(&self, kit: Option<&Path>) -> Arc<dyn LiveTools> {
        Arc::new(View { scripts: self.clone(), kit: kit.map(Path::to_path_buf), seen: Mutex::new(None) })
    }
}

/// One catalog's view: its project's kit, and the generation it last took
/// the tools at.
struct View {
    scripts: ToolScripts,
    kit: Option<PathBuf>,
    seen: Mutex<Option<u64>>,
}

impl LiveTools for View {
    fn refresh(&self) -> Refreshed {
        let mut g = self.scripts.lock();
        let (limits, store, calls) = (g.limits, g.store.clone(), g.calls);
        let mut changes = g.library.refresh(|name, src| load(&Origin::operator(name, &store), src, &limits, calls));
        let label = |name: &str| format!("tools/{name}.js");
        let mut notes = report(&mut g.generation, changes.drain(..), label);
        if let Some(kit) = &self.kit {
            let lib = g.projects.entry(kit.clone()).or_insert_with(|| Library::new(approved_dir(kit)));
            let changes = lib.refresh(|name, src| load(&Origin::project(name, kit, &store), src, &limits, calls));
            let label = |name: &str| format!("approved .construct/scripts/tools/{name}.js");
            notes.extend(report(&mut g.generation, changes.into_iter(), label));
            let lib = g.learned.entry(kit.clone()).or_insert_with(|| Library::new(learned_dir(kit)));
            let changes = lib.refresh(|name, src| load(&Origin::learned(name, kit, &store), src, &limits, calls));
            let label = |name: &str| format!("learned-tools/{name}.js");
            notes.extend(report(&mut g.generation, changes.into_iter(), label));
        }
        let mut seen = self.seen.lock_recover();
        if *seen == Some(g.generation) {
            return Refreshed { tools: None, notes };
        }
        *seen = Some(g.generation);
        let mut tools: Vec<Arc<dyn Tool>> =
            g.library.iter().map(|(_, t)| -> Arc<dyn Tool> { Arc::new(t.as_ref().clone()) }).collect();
        // The operator's script wins a name both have, even if the operator's
        // version failed to load; an approved project script wins a learned one.
        if let Some(kit) = self.kit.as_ref() {
            let approved = g.projects.get(kit);
            let known = |n: &str| g.library.has(n) || approved.is_some_and(|lib| lib.has(n));
            if let Some(lib) = approved {
                let theirs = lib.iter().filter(|(n, _)| !g.library.has(n));
                tools.extend(theirs.map(|(_, t)| -> Arc<dyn Tool> { Arc::new(t.as_ref().clone()) }));
            }
            if let Some(lib) = g.learned.get(kit) {
                let theirs = lib.iter().filter(|(n, _)| !known(n));
                tools.extend(theirs.map(|(_, t)| -> Arc<dyn Tool> { Arc::new(t.as_ref().clone()) }));
            }
        }
        Refreshed { tools: Some(tools), notes }
    }
}

/// Status lines and notes for one library's `changes`, bumping
/// `generation` when the live set changed.
pub(crate) fn report(
    generation: &mut u64,
    changes: impl Iterator<Item = Change>,
    label: impl Fn(&str) -> String,
) -> Vec<Note> {
    let mut notes = Vec::new();
    for change in changes {
        match change {
            Change::Loaded { name } => {
                *generation += 1;
                status(&format!("loaded {}", label(&name)));
            }
            Change::Removed { name } => {
                *generation += 1;
                status(&format!("removed {}", label(&name)));
            }
            Change::Failed { name, error, kept } => {
                let tail = if kept { "keeping the previous version" } else { "not loaded" };
                let detail = crate::bridge::cap(&format!("{}: {error}; {tail}", label(&name)), 300);
                status(&detail);
                notes.push(Note { class: NOTE_CLASS.into(), kind: RELOAD_FAILED.into(), detail });
            }
        }
    }
    notes
}

pub(super) fn status(line: &str) {
    eprintln!("construct: script {line}");
}
