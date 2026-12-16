//! A minimal MCP client over stdio (protocol 2025-06-18): initialize,
//! tools/list, tools/call, ping, progress and cancellation, with
//! newline-delimited JSON-RPC. Servers start lazily the first time the model
//! switches their group on, so an unused server costs nothing at startup.
//!
//! The design choice a reader must know: a server is a model-chosen action
//! like a shell command, so it runs the same way, under `construct __sandbox`
//! with the workspace policy plus what its entry adds, a scrubbed environment
//! plus the secrets it names, and the helper sweeping whatever it started.
//! Each server has its own slot, so one slow start never blocks another, and
//! a server that died is started again on its next call.
//!
//! Not supported: resources, prompts, sampling, the HTTP transports, and
//! `notifications/tools/list_changed` (tools are listed once per start, and
//! groups only grow, ADR 0005).

use crate::config::{McpServer, Paths, SandboxConfig};
use crate::sandbox::Policy;
use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::sync::{Mutex, watch};

mod conn;
pub(crate) mod content;

/// What OpenAI-compatible APIs accept as a function name: `[A-Za-z0-9_-]`,
/// at most 64 characters.
const NAME_MAX: usize = 64;

/// The wire name of a server's tool: `mcp__<server>__<tool>`, with any
/// character an API would reject replaced by `_`, and shortened to 64 with a
/// hash of the original when it is longer. Declared here and nowhere else;
/// `server_of` is its inverse (server names are checked at config load, so
/// they never need either).
pub fn wire_name(server: &str, tool: &str) -> String {
    let safe: String = tool.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    let name = format!("mcp__{server}__{safe}");
    if name.len() <= NAME_MAX {
        return name;
    }
    // FNV-1a: stable across builds, and two long names sharing a prefix
    // still get distinct wire names.
    let h = tool.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    format!("{}_{:08x}", crate::text::head(&name, NAME_MAX - 9), h as u32)
}

/// The server a wire name belongs to, if it is an MCP tool's.
pub fn server_of(name: &str) -> Option<&str> {
    name.strip_prefix("mcp__")?.split_once("__").map(|(s, _)| s)
}

/// One tool a server listed, as `tools/list` described it.
pub struct RemoteTool {
    pub name: String,
    pub description: String,
    pub schema: Value,
    /// The server's `readOnlyHint`. A hint from the server, so it only ever
    /// decides scheduling (read-only calls may run in parallel).
    pub readonly: bool,
    /// The server's `outputSchema`: the shape of a call's
    /// `structuredContent`, which a program gets in place of the text.
    pub output: Option<Value>,
}

/// What one `tools/call` gave: its text, its `structuredContent`, and the
/// images it carried, decoded (issue #490).
pub struct Called {
    pub text: String,
    pub structured: Option<Value>,
    pub images: Vec<content::RawImage>,
}

/// What one configured MCP server is doing, as the ambient rail shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum McpStatus {
    /// Configured but not started yet: servers start lazily.
    Idle,
    Starting,
    Connected {
        tools: usize,
    },
    Failed {
        error: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpSnapshot {
    pub name: String,
    pub status: McpStatus,
}

pub struct Manager {
    servers: BTreeMap<String, McpServer>,
    policies: BTreeMap<String, Policy>,
    slots: BTreeMap<String, Mutex<Option<Arc<conn::Conn>>>>,
    /// Non-blocking status for the UI; never waits on a server slot.
    status: StdMutex<BTreeMap<String, McpStatus>>,
    changed: watch::Sender<u64>,
}

impl Manager {
    pub fn new(servers: BTreeMap<String, McpServer>, sandbox: &SandboxConfig, cwd: &Path, paths: &Paths) -> Self {
        let policies = servers.iter().map(|(n, s)| (n.clone(), Policy::for_mcp(sandbox, s, cwd, paths))).collect();
        let slots = servers.keys().map(|n| (n.clone(), Mutex::new(None))).collect();
        let status = servers.keys().map(|n| (n.clone(), McpStatus::Idle)).collect();
        let (changed, _) = watch::channel(0);
        Self { servers, policies, slots, status: StdMutex::new(status), changed }
    }

    pub fn servers(&self) -> &BTreeMap<String, McpServer> {
        &self.servers
    }

    fn set_status(&self, name: &str, state: McpStatus) {
        {
            let mut status = self.status.lock().unwrap_or_else(|e| e.into_inner());
            status.insert(name.to_string(), state);
        }
        self.changed.send_modify(|v| *v = v.wrapping_add(1));
    }

    /// Every configured server and its state, in name order. Never blocks.
    pub fn statuses(&self) -> Vec<McpSnapshot> {
        let status = self.status.lock().unwrap_or_else(|e| e.into_inner());
        status.iter().map(|(name, status)| McpSnapshot { name: name.clone(), status: status.clone() }).collect()
    }

    /// A signal that bumps whenever any server's status changes.
    pub fn changed(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    /// Start a server if needed; the tools it listed.
    pub async fn ensure(&self, name: &str) -> Result<Vec<RemoteTool>> {
        let conn = self.conn(name).await?;
        Ok(conn
            .tools
            .iter()
            .map(|t| {
                let mut schema = t.get("inputSchema").cloned().unwrap_or(json!({ "type": "object" }));
                // Some providers reject a request whose schema names a dialect.
                if let Some(o) = schema.as_object_mut() {
                    o.remove("$schema");
                }
                let mut output = t.get("outputSchema").filter(|o| o.is_object()).cloned();
                if let Some(o) = output.as_mut().and_then(Value::as_object_mut) {
                    o.remove("$schema");
                }
                RemoteTool {
                    name: t["name"].as_str().unwrap_or("").to_string(),
                    description: t["description"].as_str().unwrap_or("").to_string(),
                    schema,
                    readonly: t["annotations"]["readOnlyHint"].as_bool().unwrap_or(false),
                    output,
                }
            })
            .collect())
    }

    /// The server's live connection, starting it (again, if it died) under
    /// its own lock only.
    async fn conn(&self, name: &str) -> Result<Arc<conn::Conn>> {
        let slot = self.slots.get(name).ok_or_else(|| anyhow!("no MCP server {name}"))?;
        let mut slot = slot.lock().await;
        if let Some(c) = slot.as_ref().filter(|c| c.alive()) {
            return Ok(c.clone());
        }
        *slot = None;
        self.set_status(name, McpStatus::Starting);
        match conn::start(&self.servers[name], &self.policies[name])
            .await
            .with_context(|| format!("starting MCP server {name}"))
        {
            Ok(c) => {
                let c = Arc::new(c);
                *slot = Some(c.clone());
                self.set_status(name, McpStatus::Connected { tools: c.tools.len() });
                Ok(c)
            }
            Err(e) => {
                self.set_status(name, McpStatus::Failed { error: format!("{e:#}") });
                Err(e)
            }
        }
    }

    pub async fn call(&self, server: &str, tool: &str, args: Value) -> Result<Called, String> {
        let conn = self.conn(server).await.map_err(|e| format!("{e:#}"))?;
        let idle = Duration::from_secs(self.servers[server].timeout.max(1));
        let res = conn
            .request("tools/call", json!({ "name": tool, "arguments": args }), idle)
            .await
            .map_err(|e| format!("{e:#}"))?;
        let text = content::render(&res);
        if res["isError"].as_bool().unwrap_or(false) {
            return Err(text);
        }
        Ok(Called {
            text,
            structured: res.get("structuredContent").filter(|s| !s.is_null()).cloned(),
            images: content::images(&res),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_names_are_api_safe_and_distinct() {
        assert_eq!(wire_name("docs", "resolve-library-id"), "mcp__docs__resolve-library-id");
        assert_eq!(wire_name("fs", "files.read"), "mcp__fs__files_read");
        let a = wire_name("server", &format!("{}_one", "x".repeat(70)));
        let b = wire_name("server", &format!("{}_two", "x".repeat(70)));
        assert!(a.len() == NAME_MAX && b.len() == NAME_MAX && a != b, "{a} {b}");
        assert_eq!(server_of(&a), Some("server"));
    }
}
