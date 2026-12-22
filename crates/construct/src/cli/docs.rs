//! `construct docs [topic]`: print a reference built from the running binary.

use super::{features, sources::tool_sources};
use anyhow::{Result, bail};
use construct_core::config::Config;
use construct_core::{docs, tools};

pub(super) fn run(cfg: &Config, topic: Option<&str>) -> Result<()> {
    let Some(topic) = topic else {
        print!("{}", docs::index());
        return Ok(());
    };
    if !docs::TOPICS.contains(&topic) {
        bail!("unknown docs topic {topic:?}; choose one of settings, tools or mcp");
    }
    let catalog = if topic == "tools" {
        Some(tools::Catalog::build_extended(&cfg.tools, None, &tools::Deck::default(), &tool_sources(cfg, None))?)
    } else {
        None
    };
    let text = docs::topic(topic, cfg, catalog.as_ref(), features::FEATURES).map_err(anyhow::Error::msg)?;
    print!("{text}");
    Ok(())
}
