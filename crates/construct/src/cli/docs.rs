//! `construct docs [topic]`: print a reference built from the running binary.

use super::sources::tool_sources;
use anyhow::{Result, bail};
use construct_core::config::Config;
use construct_core::{docs, tools};

pub(super) fn run(cfg: &Config, topic: Option<&str>) -> Result<()> {
    let Some(topic) = topic else {
        print!("{}", docs::index());
        return Ok(());
    };
    if !docs::TOPICS.contains(&topic) {
        bail!("unknown docs topic {topic:?}; choose one of {}", docs::TOPICS.join(", "));
    }
    let sources = tool_sources(cfg, None);
    let catalog = if matches!(topic, "tools" | docs::TOPIC_SCRIPTS) {
        Some(tools::Catalog::build_extended(&cfg.tools, None, &tools::Deck::default(), &sources)?)
    } else {
        None
    };
    let text = docs::topic(topic, cfg, catalog.as_ref(), &sources).map_err(anyhow::Error::msg)?;
    print!("{text}");
    Ok(())
}
