//! Loading the layers into `Config`: baked < stamped < global file < project
//! file < environment, the checks every layer gets, and the file-only merge an
//! edit is judged against (#583).

use super::{Config, McpServer, baked, mcp, stamp, wake};
use crate::home::Paths;
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// This project's settings file: `$CONSTRUCT_HOME/projects/<id>/config.toml`
/// (#583); never the repository's own `.construct/config.toml`.
pub fn project_config(paths: &Paths, cwd: &Path) -> PathBuf {
    crate::project::config_path(paths, cwd)
}

/// Whether a key's project-layer list is added to the global list rather than
/// replacing it.
pub(crate) fn project_list_union(path: &str) -> bool {
    baked::project_unions(path)
}

impl Config {
    /// Global file only, when no working directory is known.
    pub fn load(paths: &Paths) -> Result<Self> {
        let stamped = stamp::current()?;
        Self::finish(paths, baked::load(&paths.config(), None, stamped.map(|s| &s.config))?)
    }

    /// Every layer for a session in `cwd`: baked < stamped < global < project
    /// < env (#583).
    pub fn load_in(paths: &Paths, cwd: &Path) -> Result<Self> {
        let stamped = stamp::current()?;
        let project = project_config(paths, cwd);
        Self::finish(paths, baked::load(&paths.config(), Some(&project), stamped.map(|s| &s.config))?)
    }

    /// `text` as global `config.toml` would load at startup without a project
    /// layer: every layer, check and model lookup, nothing written.
    pub fn load_text(paths: &Paths, text: &str) -> Result<Self> {
        let stamped = stamp::current()?;
        Self::finish(paths, baked::load_global_only_text(&paths.config(), text, stamped.map(|s| &s.config))?)
    }

    /// `text` as the global file in `cwd`, with the project file on disk
    /// beside it (#583).
    pub fn load_text_global(paths: &Paths, cwd: &Path, text: &str) -> Result<Self> {
        let stamped = stamp::current()?;
        let project = project_config(paths, cwd);
        Self::finish(paths, baked::load_global_text(&paths.config(), &project, text, stamped.map(|s| &s.config))?)
    }

    /// `text` as the project file in `cwd`, with the global file on disk
    /// underneath it (#583).
    pub fn load_text_project(paths: &Paths, cwd: &Path, text: &str) -> Result<Self> {
        let stamped = stamp::current()?;
        let project = project_config(paths, cwd);
        Self::finish(paths, baked::load_project_text(&paths.config(), &project, text, stamped.map(|s| &s.config))?)
    }

    /// The two file layers alone, with defaults and no env or bake, as the
    /// seed for judging what an edit changes (#555, #583).
    pub(crate) fn file_config(global: &str, project: &str) -> Result<Self> {
        let table = baked::file_table(global, project)?;
        toml::Value::Table(table).try_into().context("in the file layers")
    }

    /// The layers merged; env overrides go over all four, then every check.
    /// A broken stamp is an error before this, before anything runs.
    fn finish(paths: &Paths, mut merged: baked::Merged) -> Result<Self> {
        let path = paths.config();
        baked::apply_env(&mut merged);
        let mut cfg: Config = toml::Value::Table(merged.table)
            .try_into()
            .with_context(|| format!("in the merged config ({})", path.display()))?;
        cfg.window_pinned = merged.window_pinned;
        cfg.provenance = merged.provenance;
        if cfg.context.apply_env() {
            cfg.provenance.insert("context.strategy".into(), "env");
        }
        if cfg.github.apply_env().map_err(anyhow::Error::msg).with_context(|| format!("in {}", path.display()))? {
            cfg.provenance.insert("github.mode".into(), "env");
        }
        cfg.apply_deck_env();
        cfg.base_url = cfg.base_url.trim_end_matches('/').to_string();
        cfg.load_catalog(&paths.models())?;
        // The model's entry (limits, endpoint) is laid over the defaults here,
        // so every consumer sees the resolved values.
        cfg.check_providers().with_context(|| format!("in {}", path.display()))?;
        cfg.select_model(&cfg.model.clone())?;
        cfg.sandbox.memory_max_bytes().map_err(anyhow::Error::msg).with_context(|| format!("in {}", path.display()))?;
        cfg.sandbox
            .validate_deny_read()
            .and_then(|()| cfg.sandbox.validate_network())
            .and_then(|()| cfg.sandbox.validate_allow_env())
            .and_then(|()| cfg.permissions.validate())
            .and_then(|()| cfg.github.validate())
            .map_err(anyhow::Error::msg)
            .with_context(|| format!("in {}", path.display()))?;
        for (name, server) in &cfg.mcp {
            mcp::check_server_name(name).with_context(|| format!("in {}", path.display()))?;
            server.validate(name).with_context(|| format!("in {}", path.display()))?;
        }
        wake::validate(&cfg.wake, &cfg.wakes)
            .and_then(|()| cfg.script.validate())
            .and_then(|()| cfg.budget.check("budget"))
            .and_then(|()| cfg.hub.check())
            .map_err(anyhow::Error::msg)
            .with_context(|| format!("in {}", path.display()))?;
        Ok(cfg)
    }

    /// The `[mcp]` table as it is on disk now, through the same layers as
    /// [`Config::load`] (#143).
    pub fn load_mcp(paths: &Paths) -> Result<BTreeMap<String, McpServer>> {
        mcp::load(paths, None)
    }

    /// The `[mcp]` table including `cwd`'s project file.
    pub fn load_mcp_in(paths: &Paths, cwd: &Path) -> Result<BTreeMap<String, McpServer>> {
        mcp::load(paths, Some(cwd))
    }
}
