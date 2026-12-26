//! The session's enabled tool groups and the model's tool definitions.
//!
//! The one design choice a reader must know: the default `all` surface is
//! materialized before the first request and then frozen. Custom `initial`
//! lists retain the older grow-only behavior for explicit experiments.

use super::{Agent, Event, Events};
use crate::tools::{ENABLE_TOOLS, Group};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;

impl Agent {
    pub(super) fn tool_defs(&self) -> Arc<Vec<Value>> {
        if let Some(defs) = &self.frozen_tool_defs { Arc::clone(defs) } else { Arc::new(self.build_tool_defs(false)) }
    }

    fn build_tool_defs(&self, frozen: bool) -> Vec<Value> {
        let mut defs = self.catalog.model_definitions(&self.groups);
        defs.extend(self.context.tools());
        let none = BTreeSet::new();
        let offer_enabled = if frozen { &none } else { &self.groups };
        let mut offer = self.catalog.offerable(offer_enabled);
        if frozen {
            // A failed MCP start cannot later join this frozen session.
            let available = self.catalog.groups();
            offer.retain(|(g, _)| available.contains(g));
        }
        let offer: Vec<(String, String)> = offer.into_iter().map(|(g, d)| (g.label(), d)).collect();
        if !offer.is_empty() {
            let labels = offer.iter().map(|(k, d)| format!("{k} ({d})")).collect::<Vec<_>>().join("; ");
            let desc = if frozen {
                format!("All available tools are already enabled; this session's tool list is fixed. Groups: {labels}.")
            } else {
                format!("Switch on more tools for this session when you need them: {labels}.")
            };
            defs.push(json!({
                "type": "function",
                "function": {
                    "name": ENABLE_TOOLS,
                    "description": desc,
                    "parameters": {
                        "type": "object",
                        "properties": { "groups": { "type": "array", "items": { "type": "string", "enum": offer.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>() } } },
                        "required": ["groups"]
                    }
                }
            }));
        }
        defs
    }

    /// Materialize and freeze the default complete tool surface. Configured
    /// MCP servers start under their existing sandbox policies; a failed start
    /// is reported and omitted rather than changing the schema later.
    pub(super) async fn initialize_tool_surface(&mut self, tx: &Events) {
        if !self.cfg.tools.fixed_surface() || self.frozen_tool_defs.is_some() {
            return;
        }
        for name in self.mcp.servers().into_keys() {
            if let Err(e) = self.catalog.start_mcp(&name).await {
                self.journal.emit(Event::Error { message: format!("MCP {name}: {e:#}") }, tx);
            }
        }
        self.groups.extend(self.catalog.groups());
        let defs = self.build_tool_defs(true);
        self.frozen_tool_defs = Some(Arc::new(defs));
    }

    pub(super) fn enable_result(&self, labels: Vec<String>) -> (String, Vec<String>) {
        if self.frozen_tool_defs.is_some() {
            ("tool list unchanged; all available tools are already enabled".into(), Vec::new())
        } else {
            (format!("enabled: {}. The new tools are available from your next step.", labels.join(", ")), labels)
        }
    }

    pub(super) async fn enable(&mut self, groups: impl IntoIterator<Item = Group>, tx: &Events) -> Vec<String> {
        if self.frozen_tool_defs.is_some() {
            return groups.into_iter().filter(|g| self.groups.contains(g)).map(|g| g.label()).collect();
        }
        let mut enabled = Vec::new();
        for g in groups {
            if let Group::Mcp(name) = &g
                && let Err(e) = self.catalog.start_mcp(name).await
            {
                self.journal.emit(Event::Error { message: format!("MCP {name}: {e:#}") }, tx);
                continue;
            }
            enabled.push(g.label());
            self.groups.insert(g);
        }
        enabled
    }
}
