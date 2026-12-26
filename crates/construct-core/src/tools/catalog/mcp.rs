//! MCP tools entering and leaving a live catalog: at the first turn for the
//! default fixed surface, lazily on `enable_tools` for a custom initial list,
//! or at a turn boundary when a hot-reloaded server is validated or removed
//! (#143). An edited server's old tools are swapped for its new listing under
//! the catalog's write lock, so a request in flight never changes mid-step.

use super::Catalog;
use crate::mcp::RemoteTool;
use crate::tools::{Group, Tool, builtin};
use anyhow::{Result, bail};
use std::sync::Arc;

impl Catalog {
    /// Retry starting an MCP server if needed and add the tools it lists, minus
    /// `[tools] disabled`. Calling it again for a started server adds nothing.
    pub async fn start_mcp(&self, server: &str) -> Result<()> {
        let Some(m) = &self.mcp else { bail!("no MCP server {server}") };
        let listed = m.ensure(server).await?;
        let has_resources = m.has_resources(server).await;
        #[expect(clippy::unwrap_used, reason = "poisoned lock: a panic elsewhere")]
        let mut tools = self.tools.write().unwrap();
        for t in listed {
            let t = builtin::mcp::McpTool::new(m, server, t);
            if !self.disabled.iter().any(|d| d == t.name()) && !tools.iter().any(|x| x.name() == t.name()) {
                tools.push(Arc::new(t));
            }
        }
        if has_resources {
            self.add_resource_tools(m, server, &mut tools);
        }
        Ok(())
    }

    fn add_resource_tools(&self, m: &Arc<crate::mcp::Manager>, server: &str, tools: &mut Vec<Arc<dyn Tool>>) {
        for tool in [
            builtin::mcp_resource::McpListResourcesTool::make(m, server),
            builtin::mcp_resource::McpReadResourceTool::make(m, server),
        ] {
            if !self.disabled.iter().any(|d| d == tool.name()) && !tools.iter().any(|x| x.name() == tool.name()) {
                tools.push(tool);
            }
        }
    }

    /// Replace the tools of a hot-reloaded MCP server with its validated
    /// listing, in place under the catalog lock.
    pub(crate) fn replace_mcp_tools(&self, server: &str, listed: Vec<RemoteTool>) {
        let Some(m) = &self.mcp else { return };
        #[expect(clippy::unwrap_used, reason = "poisoned lock: a panic elsewhere")]
        let mut tools = self.tools.write().unwrap();
        let group = Group::Mcp(server.to_string());
        tools.retain(|t| t.group() != group);
        for t in listed {
            let t = builtin::mcp::McpTool::new(m, server, t);
            if !self.disabled.iter().any(|d| d == t.name()) && !tools.iter().any(|x| x.name() == t.name()) {
                tools.push(Arc::new(t));
            }
        }
        if m.server_has_resources(server) {
            self.add_resource_tools(m, server, &mut tools);
        }
    }

    /// Remove every tool of a server dropped from the config.
    pub(crate) fn remove_mcp_tools(&self, server: &str) {
        #[expect(clippy::unwrap_used, reason = "poisoned lock: a panic elsewhere")]
        let mut tools = self.tools.write().unwrap();
        let group = Group::Mcp(server.to_string());
        tools.retain(|t| t.group() != group);
    }
}
