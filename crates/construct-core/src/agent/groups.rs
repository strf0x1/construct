//! The session's enabled tool groups: building the model's tool definitions
//! (with `enable_tools` listing the unenabled groups) and switching groups on,
//! starting any lazy MCP server on demand.
//!
//! The one design choice a reader must know: groups only ever grow (`BTreeSet`),
//! so once a group is enabled it stays in the tool list for the rest of the
//! session.

use super::{Agent, Event, Events};
use crate::tools::{ENABLE_TOOLS, Group};
use serde_json::{Value, json};

impl Agent {
    pub(super) fn tool_defs(&self) -> Vec<Value> {
        let mut defs = self.catalog.model_definitions(&self.groups);
        defs.extend(self.context.tools());
        let offer: Vec<(String, String)> =
            self.catalog.offerable(&self.groups).into_iter().map(|(g, d)| (g.label(), d)).collect();
        if !offer.is_empty() {
            let desc = format!(
                "Switch on more tools for this session when you need them: {}.",
                offer.iter().map(|(k, d)| format!("{k} ({d})")).collect::<Vec<_>>().join("; ")
            );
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

    pub(super) async fn enable(&mut self, groups: impl IntoIterator<Item = Group>, tx: &Events) -> Vec<String> {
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
