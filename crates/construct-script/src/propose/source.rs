//! `ToolSource` registration for `ToolScripts`: the script tool, code mode,
//! live reload and the learned-tool seam (#417, #186).

use super::Propose;
use crate::sandbox::Limits;
use crate::tool::{self, ToolScripts};
use construct_core::config::ToolsConfig;
use construct_core::jobs::Jobs;
use construct_core::tools::live::LiveTools;
use construct_core::tools::{Catalog, Deck, Tool, ToolSource};
use std::path::Path;
use std::sync::Arc;

impl ToolSource for ToolScripts {
    fn tools(&self, cfg: &ToolsConfig, _deck: &Deck, _jobs: &Jobs) -> anyhow::Result<Vec<Arc<dyn Tool>>> {
        let script = self.script_config();
        let wake_limits = Limits::from_cfg(script.wakes.memory_mb, &script.wakes.timeout, script.wakes.output_kb)
            .map_err(anyhow::Error::msg)?;
        let mut tools: Vec<Arc<dyn Tool>> = vec![Arc::new(Propose::new(self.clone(), wake_limits))];
        if let Some(code) = self.codemode(cfg)? {
            tools.push(code);
        }
        Ok(tools)
    }

    fn live(&self, _cfg: &ToolsConfig, kit: Option<&Path>) -> Option<Arc<dyn LiveTools>> {
        Some(self.live_view(kit))
    }

    fn install_learned_tool(
        &self,
        kit: &Path,
        name: &str,
        source: &str,
        covers: &[String],
    ) -> Option<Result<(), String>> {
        Some(self.install_learned(kit, name, source, covers))
    }

    fn learned_tools(&self, kit: &Path) -> Vec<construct_core::tools::LearnedTool> {
        tool::learned_tools(kit)
    }

    fn prune_learned_tools(&self, kit: &Path) -> Vec<construct_core::tools::LearnedTool> {
        tool::prune_learned_tools(kit)
    }

    fn learned_decisions(
        &self,
        kit: &Path,
    ) -> std::collections::BTreeMap<String, construct_core::tools::LearnedDecision> {
        tool::learned_decisions(kit)
    }

    fn record_learned_rejection(
        &self,
        kit: &Path,
        family: &str,
        decision: &construct_core::tools::LearnedDecision,
    ) -> Option<Result<(), String>> {
        Some(tool::record_learned_rejection(kit, family, decision))
    }

    fn script_docs(&self, cfg: &ToolsConfig, catalog: &Catalog) -> Option<String> {
        Some(crate::docs::render(cfg, catalog))
    }
}
