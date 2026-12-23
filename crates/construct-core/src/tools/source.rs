//! Tools defined above `construct-core`: the seam a crate such as
//! `construct-deck` plugs into, wired in by the composition root (#314).
//!
//! The design choice: a source is a factory, not a list of tools. It is asked
//! once per catalog with the config, Deck surfaces and session job registry
//! that catalog is built for, so a tool can exist only when its surface does
//! and hold its own handle to what it operates on. Its tools are added inside
//! `Catalog::build_session` after the built-ins and before the duplicate-name
//! and `[tools] disabled` checks, so `disabled = ["deck"]` and a name clash
//! behave as they do for a built-in.

use super::boundary::BoundaryHost;
use super::live::LiveTools;
use super::{SHELL_NAME, Tool};
use crate::config::ToolsConfig;
use crate::jobs::Jobs;
use crate::permission::PolicyTools;
use anyhow::Result;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

/// One learned tool script as the learning pass sees it (#186): its sequences,
/// usage/failure stats, version and source for rework.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct LearnedTool {
    pub name: String,
    pub signatures: Vec<String>,
    pub version: u32,
    pub calls: u64,
    pub successes: u64,
    pub failures: u64,
    pub retired: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub source: String,
}

/// A rejected/empty script proposal remembered for a cooldown (#186): the
/// family is skipped until recurrence grows past these counts.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct LearnedDecision {
    pub occurrences: usize,
    pub sessions: usize,
}

/// What Deck gave this task, each of which adds or changes tools. All off is
/// an ordinary session.
#[derive(Clone, Default)]
pub struct Deck {
    /// A boundary endpoint handle: the three boundary tools exist only then.
    pub boundary: Option<Arc<dyn BoundaryHost>>,
    /// Deck's GitHub gateway URL: the `developer` tool publishes through it.
    pub github: Option<String>,
    /// A coordinator's control gateway URL: the `deck` tool exists only then.
    pub control: Option<String>,
}

/// The names the engine's own prose (sandbox denials, the system prompt)
/// may use: core's shell, and whatever tools `sources` add.
pub fn policy_tools(sources: &ToolSources) -> PolicyTools {
    let edit = Some(super::edit::Edit::NAME);
    let mut tools = PolicyTools { shell: SHELL_NAME, edit, ..Default::default() };
    sources.policy_tools(&mut tools);
    tools
}

/// Something that contributes tools to a catalog.
pub trait ToolSource: Send + Sync {
    /// The tools this source adds for `cfg`, `deck`, and `jobs`, in definition order.
    fn tools(&self, cfg: &ToolsConfig, deck: &Deck, jobs: &Jobs) -> Result<Vec<Arc<dyn Tool>>>;

    /// What to tell the model when a shell command failed because the
    /// sandbox can't reach the Git metadata `git_dir` of a linked worktree:
    /// the tools of this source that work there instead. `None` when it has
    /// none (or when those tools are not active for `deck`), which is why core
    /// never names those tools itself.
    fn worktree_note(&self, _git_dir: &Path, _deck: &Deck) -> Option<String> {
        None
    }

    /// Name this source's tools that the sandbox's denials point the model
    /// at (`journal_query` for past sessions), so core never names a tool a
    /// build may not have.
    fn policy_tools(&self, _tools: &mut PolicyTools) {}

    /// This source's handle on Deck's boundary endpoint at `base_url`, for a
    /// session that has one. The engine holds it as a `BoundaryHost`, and
    /// passes it back in `Deck::boundary` when building the catalog's tools.
    fn boundary(&self, _base_url: &str) -> Option<Arc<dyn BoundaryHost>> {
        None
    }

    /// Tools of this source that change while the session runs, asked again
    /// at each turn's start (`live`); `None` when it has none. `kit` is the
    /// session's project kit (`$CONSTRUCT_HOME/projects/<id>`), `None` for a
    /// catalog built outside a session.
    fn live(&self, _cfg: &ToolsConfig, _kit: Option<&Path>) -> Option<Arc<dyn LiveTools>> {
        None
    }

    /// Install a learner-proposed tool script into the project's `kit`
    /// (#186), covering the candidate sequence signatures in `covers`. `None`
    /// when this source does not own learned tool scripts; `Some` with the
    /// load/validation result otherwise.
    fn install_learned_tool(
        &self,
        _kit: &Path,
        _name: &str,
        _source: &str,
        _covers: &[String],
    ) -> Option<Result<(), String>> {
        None
    }

    /// The learned tool scripts in this project's `kit` (active and retired),
    /// for suppression and revision context (#186).
    fn learned_tools(&self, _kit: &Path) -> Vec<LearnedTool> {
        Vec::new()
    }

    /// Advance probation for learned tools that have never been called and
    /// archive the ones past their limit; returns the newly retired tools.
    fn prune_learned_tools(&self, _kit: &Path) -> Vec<LearnedTool> {
        Vec::new()
    }

    /// Rejected/empty proposal decisions remembered for `kit`, by family.
    fn learned_decisions(&self, _kit: &Path) -> BTreeMap<String, LearnedDecision> {
        BTreeMap::new()
    }

    /// Remember a rejected/empty proposal for `family` in `kit`.
    fn record_learned_rejection(
        &self,
        _kit: &Path,
        _family: &str,
        _decision: &LearnedDecision,
    ) -> Option<Result<(), String>> {
        None
    }

    /// Generated TypeScript reference for scripts (`construct docs scripts`,
    /// `reference/scripts`, #584), built from the bridge and `catalog`. `None`
    /// when this source does not provide scripts.
    fn script_docs(&self, _cfg: &ToolsConfig, _catalog: &super::Catalog) -> Option<String> {
        None
    }
}

/// The sources a session's catalog is built with. Cheap to clone and share.
#[derive(Clone, Default)]
pub struct ToolSources {
    sources: Vec<Arc<dyn ToolSource>>,
    /// The binary's Cargo features, as `construct manifest` reports them, so
    /// a reference read from the session says what this build has.
    features: &'static [&'static str],
}

impl ToolSources {
    pub fn with(mut self, source: impl ToolSource + 'static) -> Self {
        self.sources.push(Arc::new(source));
        self
    }

    /// Record the binary's Cargo features for session references.
    pub fn with_features(mut self, features: &'static [&'static str]) -> Self {
        self.features = features;
        self
    }

    pub fn features(&self) -> &'static [&'static str] {
        self.features
    }

    /// The first source's boundary handle for `base_url`.
    pub fn boundary(&self, base_url: &str) -> Option<Arc<dyn BoundaryHost>> {
        self.sources.iter().find_map(|s| s.boundary(base_url))
    }

    /// The first source's note for a linked worktree out of reach.
    pub fn worktree_note(&self, git_dir: &Path, deck: &Deck) -> Option<String> {
        self.sources.iter().find_map(|s| s.worktree_note(git_dir, deck))
    }

    /// Every source's names for the sandbox's denials.
    pub fn policy_tools(&self, tools: &mut PolicyTools) {
        for s in &self.sources {
            s.policy_tools(tools);
        }
    }

    /// Install a learner-proposed tool script into `kit`: the source that owns
    /// learned tools validates and writes it (#186).
    pub fn install_learned_tool(&self, kit: &Path, name: &str, source: &str, covers: &[String]) -> Result<(), String> {
        for s in &self.sources {
            if let Some(result) = s.install_learned_tool(kit, name, source, covers) {
                return result;
            }
        }
        Err("learned tool scripts need a build with the `script` feature".into())
    }

    /// The learned tool scripts in `kit`, active and retired.
    pub fn learned_tools(&self, kit: &Path) -> Vec<LearnedTool> {
        self.sources.iter().flat_map(|s| s.learned_tools(kit)).collect()
    }

    /// The active learned tool script names in `kit`.
    pub fn learned_tool_names(&self, kit: &Path) -> Vec<String> {
        self.learned_tools(kit).into_iter().filter(|t| !t.retired).map(|t| t.name).collect()
    }

    /// Advance probation for learned tools in `kit`; returns newly retired ones.
    pub fn prune_learned_tools(&self, kit: &Path) -> Vec<LearnedTool> {
        self.sources.iter().flat_map(|s| s.prune_learned_tools(kit)).collect()
    }

    /// Rejected/empty proposal decisions for `kit`.
    pub fn learned_decisions(&self, kit: &Path) -> BTreeMap<String, LearnedDecision> {
        let mut out = BTreeMap::new();
        for s in &self.sources {
            out.extend(s.learned_decisions(kit));
        }
        out
    }

    /// Remember a rejected/empty proposal for `family` in `kit`.
    pub fn record_learned_rejection(&self, kit: &Path, family: &str, decision: &LearnedDecision) -> Result<(), String> {
        for s in &self.sources {
            if let Some(result) = s.record_learned_rejection(kit, family, decision) {
                return result;
            }
        }
        Ok(())
    }

    /// Generated script reference (`construct docs scripts`, #584), when a
    /// registered source provides scripts.
    pub fn script_docs(&self, cfg: &ToolsConfig, catalog: &super::Catalog) -> Option<String> {
        self.sources.iter().find_map(|s| s.script_docs(cfg, catalog))
    }

    pub(super) fn live(&self, cfg: &ToolsConfig, kit: Option<&Path>) -> Vec<Arc<dyn LiveTools>> {
        self.sources.iter().filter_map(|s| s.live(cfg, kit)).collect()
    }

    pub(super) fn tools(&self, cfg: &ToolsConfig, deck: &Deck, jobs: &Jobs) -> Result<Vec<Arc<dyn Tool>>> {
        let mut out = Vec::new();
        for s in &self.sources {
            out.extend(s.tools(cfg, deck, jobs)?);
        }
        Ok(out)
    }
}
