//! Constructing a `Ctx` and attaching the session's handles: its `Perms`,
//! redactor, GitHub session and the config/catalog used by generated skill
//! references. Kept apart from the fields and helpers in `mod.rs` so the
//! struct's surface stays one screen.

use super::super::{Catalog, SHELL_NAME, ToolSources};
use super::{Ctx, OUTPUT_MAX};
use crate::config::{Config, Paths};
use crate::guard::Redactor;
use crate::permission::{Perms, PolicyTools};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;
use tokio::sync::watch;

impl Ctx {
    pub fn new(
        cwd: PathBuf,
        paths: Paths,
        memory: crate::memory::Store,
        cancel: watch::Receiver<bool>,
        sandbox: crate::sandbox::Policy,
    ) -> Self {
        let tools = PolicyTools { shell: SHELL_NAME, ..Default::default() };
        let perms = Arc::new(Perms::new(&paths, sandbox).with_tools(tools));
        Self::with_perms(cwd, paths, memory, cancel, perms)
    }

    /// Construct a `Ctx` sharing an existing session `Perms` handle.
    pub(crate) fn with_perms(
        cwd: PathBuf,
        paths: Paths,
        memory: crate::memory::Store,
        cancel: watch::Receiver<bool>,
        perms: Arc<Perms>,
    ) -> Self {
        let skills = memory.skills(&paths);
        let redactor = Arc::new(Redactor::for_workspace(cwd.clone()));
        Self {
            cwd,
            paths,
            cancel,
            memory,
            skills,
            config: Config::default(),
            catalog: None,
            sources: ToolSources::default(),
            perms,
            github: Arc::new(crate::github::Session::off()),
            read_files: Mutex::new(HashSet::new()),
            config_seen: Mutex::new(HashMap::new()),
            shell_blocked: Default::default(),
            output_max: OUTPUT_MAX.into(),
            redactor,
            spill_redacted: AtomicUsize::new(0),
            shows_images: Default::default(),
            sees_images: Default::default(),
            learner_skill_cap: false,
        }
    }

    /// Enforce the learner's per-patch skill growth cap on `skill_manage` writes (#6).
    pub(crate) fn with_learner_skill_cap(mut self) -> Self {
        self.learner_skill_cap = true;
        self
    }

    /// Share one session `Redactor` with the background jobs registry (#450).
    pub(crate) fn with_redactor(mut self, redactor: Arc<Redactor>) -> Self {
        self.redactor = redactor;
        self
    }

    /// Attach the session's config, catalog and registered tool sources for
    /// generated skill references.
    pub(crate) fn with_docs(mut self, config: Config, catalog: Arc<Catalog>, sources: ToolSources) -> Self {
        self.config = config;
        self.catalog = Some(catalog);
        self.sources = sources;
        self
    }
}
