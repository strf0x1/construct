//! The session's enabled tool groups and the model's tool definitions.
//!
//! The one design choice a reader must know: the default `all` surface
//! materializes every available group before the first request and omits
//! `enable_tools` from the wire, caching the serialized definitions across
//! requests until an explicit turn-boundary reload (MCP config edit,
//! `notifications/tools/list_changed`, or live script reload) changes the
//! catalog. Custom `initial` lists retain grow-only behavior for experiments.

use super::{Agent, Event, Events};
use crate::tools::{Catalog, ENABLE_TOOLS, Group};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct ToolSurface {
    ready: bool,
    cached: Option<Arc<Vec<Value>>>,
}

/// The definitions a request carries with the groups `on`: theirs, `extra`
/// (the context strategy's own) and, unless the surface is `complete`,
/// `enable_tools` for the rest.
pub(super) fn definitions(catalog: &Catalog, on: &BTreeSet<Group>, extra: Vec<Value>, complete: bool) -> Vec<Value> {
    let mut defs = catalog.model_definitions(on);
    defs.extend(extra);
    if complete {
        // Every available group is already enabled on request one, so
        // advertising a no-op `enable_tools` schema would only waste tokens.
        return defs;
    }
    let offer: Vec<(String, String)> = catalog.offerable(on).into_iter().map(|(g, d)| (g.label(), d)).collect();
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

impl Agent {
    pub(super) fn tool_defs(&self) -> Arc<Vec<Value>> {
        if let Some(defs) = &self.tool_surface.cached {
            Arc::clone(defs)
        } else {
            Arc::new(self.build_tool_defs(self.cfg.tools.fixed_surface()))
        }
    }

    pub(super) fn invalidate_tool_defs(&mut self) {
        self.tool_surface.cached = None;
    }

    fn build_tool_defs(&self, complete: bool) -> Vec<Value> {
        definitions(&self.catalog, &self.groups, self.context.tools(), complete)
    }

    /// Materialize and cache the default complete tool surface. Configured MCP
    /// servers start once under their existing sandbox policies; a failed start
    /// is reported and omitted rather than retried on later turns. Turn-boundary
    /// reloads invalidate the cache so newly approved MCP servers or script
    /// tools appear on the next turn without mutating definitions mid-turn.
    pub(super) async fn initialize_tool_surface(&mut self, tx: &Events) {
        if !self.cfg.tools.fixed_surface() {
            return;
        }
        if !self.tool_surface.ready {
            for name in self.mcp.servers().into_keys() {
                if let Err(e) = self.catalog.start_mcp(&name).await {
                    self.journal.emit(Event::Error { message: format!("MCP {name}: {e:#}") }, tx);
                }
            }
            self.tool_surface.ready = true;
        }
        self.groups.extend(self.catalog.groups());
        if self.tool_surface.cached.is_none() {
            let defs = self.build_tool_defs(true);
            self.tool_surface.cached = Some(Arc::new(defs));
        }
    }

    pub(super) fn enable_result(&self, labels: Vec<String>) -> (String, Vec<String>) {
        if self.cfg.tools.fixed_surface() {
            ("tool list unchanged; all available tools are already enabled".into(), Vec::new())
        } else {
            (format!("enabled: {}. The new tools are available from your next step.", labels.join(", ")), labels)
        }
    }

    pub(super) async fn enable(&mut self, groups: impl IntoIterator<Item = Group>, tx: &Events) -> Vec<String> {
        if self.cfg.tools.fixed_surface() && self.tool_surface.ready {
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
