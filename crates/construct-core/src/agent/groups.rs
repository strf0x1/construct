//! The session's enabled tool groups and the model's tool definitions.
//!
//! The one design choice a reader must know: the default `all` surface
//! materializes every available group before the first request and omits
//! `enable_tools` from the wire, caching the serialized definitions across
//! requests until an explicit turn-boundary reload (MCP config edit,
//! `notifications/tools/list_changed`, or live script reload) changes the
//! catalog. Custom `initial` lists retain grow-only behavior for experiments.

use super::{Agent, Event, Events};
use crate::tools::repair::parse_args;
use crate::tools::{Catalog, ENABLE_TOOLS, Group};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Default)]
pub(super) struct ToolSurface {
    ready: bool,
    cached: Option<Arc<Vec<Value>>>,
    /// Why a configured MCP server is missing from the surface, by name.
    failed: BTreeMap<String, String>,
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

/// What came of switching groups on: the labels now on, and what is not,
/// each with why.
#[derive(Default)]
pub(super) struct Enabled {
    pub on: Vec<String>,
    pub failed: Vec<(String, String)>,
}

const NO_TOOLS: &str = "it has no tools in this session";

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
                    self.tool_surface.failed.insert(name, format!("{e:#}"));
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

    /// Answer an `enable_tools` call: whether it gave the model anything, the
    /// text, and the groups newly on. A group that is not on is named with its
    /// reason, so the model doesn't wait for tools that never arrive.
    pub(super) async fn enable_call(&mut self, args: &str, tx: &Events) -> (bool, String, Vec<String>) {
        let args: Value = parse_args(args).map(|(v, _)| v).unwrap_or_default();
        let named: Vec<&str> =
            args["groups"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        let (mut want, mut unknown) = (vec![], vec![]);
        for label in named {
            match Group::parse(label) {
                Some(g) => want.push(g),
                None => unknown.push((label.to_string(), "no such group".to_string())),
            }
        }
        let Enabled { on, mut failed } = self.enable(want, tx).await;
        failed.extend(unknown);
        let fixed = self.cfg.tools.fixed_surface();
        let ok = !on.is_empty() || (fixed && failed.is_empty());
        let mut out = vec![];
        if fixed {
            out.push("tool list unchanged; all available tools are already enabled".to_string());
        } else if ok {
            out.push(format!("enabled: {}. The new tools are available from your next step.", on.join(", ")));
        } else if failed.is_empty() {
            out.push("nothing enabled: name at least one group in `groups`.".into());
        }
        if !failed.is_empty() {
            let failed: Vec<String> = failed.iter().map(|(g, why)| format!("{g} ({why})")).collect();
            out.push(format!("not enabled: {}.", failed.join("; ")));
        }
        let text = format!("{}{}", if ok { "" } else { "Error: " }, out.join("\n"));
        // A server's own error may quote its environment or command line.
        (ok, self.ctx.redact(&text).text, if fixed { vec![] } else { on })
    }

    pub(super) async fn enable(&mut self, groups: impl IntoIterator<Item = Group>, tx: &Events) -> Enabled {
        let mut enabled = Enabled::default();
        if self.cfg.tools.fixed_surface() && self.tool_surface.ready {
            for g in groups {
                if self.groups.contains(&g) {
                    enabled.on.push(g.label());
                    continue;
                }
                let why = match &g {
                    Group::Mcp(name) => self.tool_surface.failed.get(name).cloned(),
                    _ => None,
                };
                enabled.failed.push((g.label(), why.unwrap_or_else(|| NO_TOOLS.into())));
            }
            return enabled;
        }
        for g in groups {
            if let Group::Mcp(name) = &g
                && let Err(e) = self.catalog.start_mcp(name).await
            {
                self.journal.emit(Event::Error { message: format!("MCP {name}: {e:#}") }, tx);
                enabled.failed.push((g.label(), format!("{e:#}")));
                continue;
            }
            if self.catalog.definitions([&g]).is_empty() {
                enabled.failed.push((g.label(), NO_TOOLS.into()));
            } else {
                enabled.on.push(g.label());
            }
            self.groups.insert(g);
        }
        enabled
    }
}
