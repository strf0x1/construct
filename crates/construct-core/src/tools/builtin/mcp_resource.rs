//! MCP resources as on-demand read-only tools.
//!
//! The design choice: a server that advertises `resources` gets two tools,
//! `list_resources` and `read_resource`, registered with its other tools;
//! servers without the capability get none, so the catalog stays lean.

use crate::mcp::{Manager, wire_name};
use crate::tools::{Ctx, Display, Group, Output, Tool, ToolError, ToolKind, arg, def, obj};
use serde_json::{Value, json};
use std::sync::Arc;

struct ResourceTool {
    name: String,
    server: String,
    list: bool,
    definition: Value,
    manager: Arc<Manager>,
}

impl ResourceTool {
    fn new(manager: &Arc<Manager>, server: &str, list: bool) -> Self {
        let name = wire_name(server, if list { "list_resources" } else { "read_resource" });
        let definition = if list {
            def(&name, "List the MCP server's resources", obj(json!({}), &[]))
        } else {
            def(&name, "Read an MCP server resource by URI", obj(json!({ "uri": { "type": "string" } }), &["uri"]))
        };
        Self { name, server: server.to_string(), list, definition, manager: manager.clone() }
    }
}

#[async_trait::async_trait]
impl Tool for ResourceTool {
    fn name(&self) -> &str {
        &self.name
    }
    fn group(&self) -> Group {
        Group::Mcp(self.server.clone())
    }
    fn definition(&self) -> Value {
        self.definition.clone()
    }
    fn readonly(&self) -> bool {
        true
    }
    fn kind(&self) -> ToolKind {
        if self.list { ToolKind::Search } else { ToolKind::Read }
    }
    fn display(&self) -> Display {
        if self.list { Display::default() } else { Display { primary_arg: "uri", preview_lines: 0 } }
    }
    async fn call(&self, ctx: &Ctx, args: Value) -> Result<Output, ToolError> {
        if self.list {
            let resources = self.manager.list_resources(&self.server).await.map_err(ToolError::from)?;
            if resources.is_empty() {
                return Ok(Output::plain("no resources"));
            }
            let lines: Vec<String> = resources
                .iter()
                .map(|r| match &r.mime_type {
                    Some(m) if !r.description.is_empty() => format!("{}  {}  ({m}) — {}", r.uri, r.name, r.description),
                    Some(m) => format!("{}  {}  ({m})", r.uri, r.name),
                    None if !r.description.is_empty() => format!("{}  {} — {}", r.uri, r.name, r.description),
                    None => format!("{}  {}", r.uri, r.name),
                })
                .collect();
            Ok(Output::plain(lines.join("\n")))
        } else {
            let uri = arg(&args, "uri").ok_or_else(|| ToolError::from("uri is required"))?;
            let called = self.manager.read_resource(&self.server, uri).await.map_err(ToolError::from)?;
            let mut out = Output::plain(called.text);
            if !called.images.is_empty() {
                super::mcp::attach(ctx, &mut out, called.images);
            }
            Ok(out)
        }
    }
}

pub struct McpListResourcesTool;
impl McpListResourcesTool {
    pub fn make(manager: &Arc<Manager>, server: &str) -> Arc<dyn Tool> {
        Arc::new(ResourceTool::new(manager, server, true))
    }
}

pub struct McpReadResourceTool;
impl McpReadResourceTool {
    pub fn make(manager: &Arc<Manager>, server: &str) -> Arc<dyn Tool> {
        Arc::new(ResourceTool::new(manager, server, false))
    }
}
