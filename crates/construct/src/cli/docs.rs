//! `construct docs [topic]`: print a reference built from the running binary.

use super::{features, sources::tool_sources};
use anyhow::{Result, bail};
use construct_core::config::Config;
use construct_core::{docs, tools};

pub(super) fn run(cfg: &Config, topic: Option<&str>) -> Result<()> {
    match topic {
        None => print!("{}", docs::index()),
        Some("settings") => print!("{}", docs::settings(cfg)),
        Some("tools") => {
            let catalog =
                tools::Catalog::build_extended(&cfg.tools, None, &tools::Deck::default(), &tool_sources(cfg, None))?;
            print!("{}", docs::tools(cfg, &catalog, features::FEATURES));
        }
        Some("mcp") => print!("{}", docs::mcp()),
        Some(other) => bail!("unknown docs topic {other:?}; choose one of settings, tools or mcp"),
    }
    Ok(())
}
