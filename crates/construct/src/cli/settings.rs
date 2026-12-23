//! Resolve the command's configuration and global overrides. Local hub
//! inspection and shutdown must work even when the service cannot load
//! its configuration, and never use a model or tools.

use super::Cli;
use anyhow::{Context, Result};
use construct_core::config::{Config, Paths, PermissionMode};

pub(super) fn load(cli: &Cli, paths: &Paths) -> Result<Config> {
    #[cfg(feature = "hub")]
    if let Some(super::Cmd::Hub(args)) = &cli.cmd
        && args.local_control()
    {
        return Ok(Config::default());
    }
    let mut cfg = Config::load_in(paths, &std::env::current_dir().unwrap_or_default())?;
    if let Some(m) = &cli.model {
        cfg.select_model(m).context("--model")?;
    }
    if let Some(m) = &cli.mode {
        cfg.permissions.mode = PermissionMode::parse(m).map_err(anyhow::Error::msg)?;
    }
    Ok(cfg)
}
