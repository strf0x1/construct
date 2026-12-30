//! The runtime registry of configured MCP servers, their sandbox policies,
//! live connections and UI status. A turn boundary asks it to validate and
//! swap in an added or edited server (`install`) or drop a removed one; a
//! failed reload keeps the previous entry and tools intact (#143, ADR 0079).

use super::conn::{self, Conn};
use super::{Called, McpSnapshot, McpStatus, RemoteTool};
use crate::config::{McpServer, Paths, SandboxConfig};
use crate::lock::MutexRecover;
use crate::sandbox::Policy;
use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::sync::{Mutex, watch};

type Slot = Arc<Mutex<Option<Arc<Conn>>>>;

struct Entry {
    server: McpServer,
    policy: Policy,
    slot: Slot,
}

struct Inner {
    entries: BTreeMap<String, Entry>,
    status: BTreeMap<String, McpStatus>,
}

pub struct Manager {
    inner: StdMutex<Inner>,
    roots: Arc<Vec<conn::Root>>,
    /// Non-blocking signal for the UI; never waits on a server slot.
    changed: watch::Sender<u64>,
}

impl Manager {
    pub fn new(servers: BTreeMap<String, McpServer>, sandbox: &SandboxConfig, cwd: &Path, paths: &Paths) -> Self {
        let entries: BTreeMap<String, Entry> = servers
            .into_iter()
            .map(|(name, server)| {
                let policy = Policy::for_mcp(sandbox, &server, cwd, paths);
                (name, Entry { server, policy, slot: Arc::new(Mutex::new(None)) })
            })
            .collect();
        let status = entries.keys().map(|name| (name.clone(), McpStatus::Idle)).collect();
        let (changed, _) = watch::channel(0);
        Self { inner: StdMutex::new(Inner { entries, status }), roots: Arc::new(conn::roots::from_cwd(cwd)), changed }
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock_recover()
    }

    fn bump(&self) {
        self.changed.send_modify(|v| *v = v.wrapping_add(1));
    }

    fn set_status(&self, name: &str, state: McpStatus) {
        self.inner().status.insert(name.to_string(), state);
        self.bump();
    }

    /// Every configured server, in name order.
    pub fn servers(&self) -> BTreeMap<String, McpServer> {
        self.inner().entries.iter().map(|(name, e)| (name.clone(), e.server.clone())).collect()
    }

    /// The configured entry for one server, if it exists.
    pub fn server(&self, name: &str) -> Option<McpServer> {
        self.inner().entries.get(name).map(|e| e.server.clone())
    }

    /// Every configured server and its state, in name order. Never blocks.
    pub fn statuses(&self) -> Vec<McpSnapshot> {
        self.inner()
            .status
            .iter()
            .map(|(name, status)| McpSnapshot { name: name.clone(), status: status.clone() })
            .collect()
    }

    /// A signal that bumps whenever any server's config or status changes.
    pub fn changed(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    fn lookup(&self, name: &str) -> Result<(McpServer, Policy, Slot)> {
        let inner = self.inner();
        let entry = inner.entries.get(name).ok_or_else(|| anyhow!("no MCP server {name}"))?;
        Ok((entry.server.clone(), entry.policy.clone(), entry.slot.clone()))
    }

    /// Whether a live connection for `name` advertised `resources`, without
    /// starting it or blocking. For the sync catalog refresh path.
    pub fn server_has_resources(&self, name: &str) -> bool {
        let Ok(inner) = self.inner.try_lock() else { return false };
        let Some(entry) = inner.entries.get(name) else { return false };
        let Ok(slot) = entry.slot.try_lock() else { return false };
        slot.as_ref().is_some_and(|c| c.alive() && c.caps().resources)
    }

    /// Start a server if needed; the tools it listed.
    pub async fn ensure(&self, name: &str) -> Result<Vec<RemoteTool>> {
        let conn = self.conn(name).await?;
        Ok(remote_tools(&conn))
    }

    /// The server's live connection, starting it (again, if it died) under
    /// its own lock only.
    pub(super) async fn conn(&self, name: &str) -> Result<Arc<Conn>> {
        let (cfg, policy, slot) = self.lookup(name)?;
        let mut slot = slot.lock().await;
        if let Some(c) = slot.as_ref().filter(|c| c.alive()) {
            return Ok(c.clone());
        }
        *slot = None;
        self.set_status(name, McpStatus::Starting);
        match conn::start(name, &cfg, &policy, self.roots.clone())
            .await
            .with_context(|| format!("starting MCP server {name}"))
        {
            Ok(c) => {
                let c = Arc::new(c);
                let tools = c.tools().len();
                *slot = Some(c.clone());
                self.set_status(name, McpStatus::Connected { tools });
                Ok(c)
            }
            Err(e) => {
                self.set_status(name, McpStatus::Failed { error: format!("{e:#}") });
                Err(e)
            }
        }
    }

    /// Start `cfg` under `policy` before swapping it in for `name`. A new or
    /// edited server is only live once its handshake and tool listing succeed;
    /// an edited server that fails keeps its previous config, connection and
    /// tools, while a new one is remembered as failed so its error is shown.
    pub async fn install(&self, name: &str, cfg: McpServer, policy: Policy) -> Result<Vec<RemoteTool>, String> {
        let existed = self.inner().entries.contains_key(name);
        match conn::start(name, &cfg, &policy, self.roots.clone()).await {
            Ok(c) => {
                let c = Arc::new(c);
                let tools = remote_tools(&c);
                let entry = Entry { server: cfg, policy, slot: Arc::new(Mutex::new(Some(c))) };
                {
                    let mut inner = self.inner();
                    inner.entries.insert(name.to_string(), entry);
                    inner.status.insert(name.to_string(), McpStatus::Connected { tools: tools.len() });
                }
                self.bump();
                Ok(tools)
            }
            Err(e) => {
                let error = format!("{e:#}");
                if existed {
                    self.set_status(name, McpStatus::Failed { error: format!("reload failed: {error}") });
                } else {
                    let entry = Entry { server: cfg, policy, slot: Arc::new(Mutex::new(None)) };
                    {
                        let mut inner = self.inner();
                        inner.entries.insert(name.to_string(), entry);
                        inner.status.insert(name.to_string(), McpStatus::Failed { error: error.clone() });
                    }
                    self.bump();
                }
                Err(error)
            }
        }
    }

    /// Drop a server removed from the config. Its tools are removed from the
    /// catalog by the caller; in-flight calls finish on their own `Arc<Conn>`.
    pub fn remove(&self, name: &str) {
        let removed = {
            let mut inner = self.inner();
            inner.status.remove(name);
            inner.entries.remove(name)
        };
        if removed.is_some() {
            self.bump();
        }
    }

    /// Close every live server the way an end of run should: each connection's
    /// stdin closes so the server drains what is buffered - a
    /// `notifications/cancelled` for a call that timed out, say - reads EOF and
    /// exits, and the process is waited for. A run that exits without this lets
    /// the sandbox helper sweep a server before it has read the notification.
    pub async fn shutdown(&self) {
        let slots: Vec<Slot> = self.inner().entries.values().map(|e| e.slot.clone()).collect();
        for slot in slots {
            let conn = slot.lock().await.take();
            let Some(conn) = conn else { continue };
            match Arc::try_unwrap(conn) {
                Ok(conn) => conn.shutdown().await,
                // An in-flight call still holds the connection; the last
                // owner's Drop cleans it up, so there is nothing to wait for.
                Err(arc) => drop(arc),
            }
        }
    }

    /// Refresh any live server that emitted `notifications/tools/list_changed`
    /// (or re-initialized after an expired HTTP session) since the last turn
    /// boundary (#520, ADR 0063). Returns each refreshed server's new tool list
    /// or its error; a failed refresh leaves the previous tools intact.
    pub async fn refresh_dirty(&self) -> Vec<(String, Result<Vec<RemoteTool>, String>)> {
        let slots: Vec<(String, Slot)> =
            self.inner().entries.iter().map(|(name, e)| (name.clone(), e.slot.clone())).collect();
        let mut refreshed = Vec::new();
        for (name, slot) in slots {
            let conn = {
                let g = slot.lock().await;
                g.as_ref().filter(|c| c.alive()).cloned()
            };
            let Some(conn) = conn else { continue };
            if !conn.take_tools_dirty() {
                continue;
            }
            match conn.list_tools().await {
                Ok(raw) => {
                    conn.set_tools(raw);
                    let listed = remote_tools(&conn);
                    self.set_status(&name, McpStatus::Connected { tools: listed.len() });
                    refreshed.push((name, Ok(listed)));
                }
                Err(e) => {
                    refreshed.push((name, Err(format!("{e:#}"))));
                }
            }
        }
        refreshed
    }

    pub async fn call(&self, server: &str, tool: &str, args: Value) -> Result<Called, String> {
        let conn = self.conn(server).await.map_err(|e| format!("{e:#}"))?;
        let timeout = self.server(server).map_or(300, |s| s.timeout.max(1));
        let res = conn
            .request("tools/call", json!({ "name": tool, "arguments": args }), Duration::from_secs(timeout))
            .await
            .map_err(|e| format!("{e:#}"))?;
        let text = super::content::render(&res);
        if res["isError"].as_bool().unwrap_or(false) {
            return Err(text);
        }
        Ok(Called {
            text,
            structured: res.get("structuredContent").filter(|s| !s.is_null()).cloned(),
            images: super::content::images(&res),
        })
    }
}

fn remote_tools(conn: &Conn) -> Vec<RemoteTool> {
    conn.tools()
        .into_iter()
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
        .collect()
}
