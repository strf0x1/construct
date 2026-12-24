//! One live MCP server connection: stdio (`conn/stdio.rs`) or Streamable HTTP
//! with legacy HTTP+SSE fallback (`conn/http.rs`).
//!
//! The design choice: both transports share the same handshake, `tools/list`
//! pagination, protocol-version negotiation (`2025-11-25` down to
//! `2024-11-05`), and a `tools_dirty` flag set on
//! `notifications/tools/list_changed` so `Manager` refreshes tools only at
//! turn boundaries (ADR 0063, never mid-step).

use crate::config::McpServer;
use crate::sandbox::Policy;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::{Notify, oneshot};

mod http;
mod request;
pub(super) mod roots;
mod sse;
mod stdio;

pub(super) use roots::Root;

/// Protocol versions this client speaks; it asks for the first.
pub(super) const VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// Startup requests (initialize, tools/list) get this long.
pub(super) const START_TIMEOUT: Duration = Duration::from_secs(30);
/// `tools/list` pages followed before giving up on a server that never ends.
pub(super) const MAX_PAGES: usize = 100;
/// Bound on best-effort `notifications/cancelled` writes.
pub(super) const CANCEL_WRITE_TIMEOUT: Duration = Duration::from_millis(500);

pub(super) struct Waiter {
    pub tx: oneshot::Sender<Value>,
    pub progress: Arc<Notify>,
}

#[derive(Default)]
pub(super) struct Inner {
    pub pending: HashMap<u64, Waiter>,
    pub dead: bool,
}

#[derive(Default)]
pub(super) struct State(std::sync::Mutex<Inner>);

impl State {
    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // A poisoned lock means a panic mid-insert; the map is still usable.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// False once the server is gone: the caller must not wait.
    pub(super) fn insert(&self, id: u64, w: Waiter) -> bool {
        let mut s = self.lock();
        if s.dead {
            return false;
        }
        s.pending.insert(id, w);
        true
    }

    pub(super) fn take(&self, id: u64) -> Option<Waiter> {
        self.lock().pending.remove(&id)
    }

    pub(super) fn progress(&self, id: u64) {
        if let Some(w) = self.lock().pending.get(&id) {
            w.progress.notify_one();
        }
    }

    /// The server stream ended: dropping every sender fails every waiter.
    pub(super) fn close(&self) {
        let mut s = self.lock();
        s.dead = true;
        s.pending.clear();
    }
}

enum Transport {
    Stdio(stdio::StdioConn),
    Http(http::HttpConn),
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ServerCaps {
    pub tools: bool,
    pub resources: bool,
    pub prompts: bool,
}

pub(super) struct Conn {
    transport: Transport,
    tools_dirty: Arc<AtomicBool>,
    tools: std::sync::Mutex<Vec<Value>>,
    caps: ServerCaps,
}

impl Conn {
    pub fn caps(&self) -> ServerCaps {
        self.caps
    }

    pub fn alive(&self) -> bool {
        match &self.transport {
            Transport::Stdio(s) => s.alive(),
            Transport::Http(h) => h.alive(),
        }
    }

    pub fn tools(&self) -> Vec<Value> {
        self.tools.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_tools(&self, tools: Vec<Value>) {
        *self.tools.lock().unwrap_or_else(|e| e.into_inner()) = tools;
    }

    /// Whether the server emitted `notifications/tools/list_changed` (or
    /// re-initialized after an expired HTTP session) since the last refresh.
    pub fn take_tools_dirty(&self) -> bool {
        self.tools_dirty.swap(false, Ordering::AcqRel)
    }

    pub async fn request(&self, method: &str, params: Value, idle: Duration) -> Result<Value> {
        match &self.transport {
            Transport::Stdio(s) => s.request(method, params, idle).await,
            Transport::Http(h) => h.request(method, params, idle).await,
        }
    }

    async fn notify(&self, method: &str) -> Result<()> {
        match &self.transport {
            Transport::Stdio(s) => s.notify(method).await,
            Transport::Http(h) => h.notify(method).await,
        }
    }

    /// Fetch every page of `tools/list`.
    pub async fn list_tools(&self) -> Result<Vec<Value>> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let params = cursor.as_ref().map_or(json!({}), |c| json!({ "cursor": c }));
            let res = self.request("tools/list", params, START_TIMEOUT).await.context("listing tools")?;
            tools.extend(res["tools"].as_array().cloned().unwrap_or_default());
            let next = res["nextCursor"].as_str().map(String::from);
            if next.is_none() || next == cursor {
                return Ok(tools);
            }
            cursor = next;
        }
        bail!("tools/list did not end after {MAX_PAGES} pages")
    }

    pub async fn shutdown(self) {
        match self.transport {
            Transport::Stdio(s) => s.shutdown().await,
            Transport::Http(h) => h.shutdown().await,
        }
    }
}

pub(super) async fn start(name: &str, cfg: &McpServer, policy: &Policy, roots: Arc<Vec<Root>>) -> Result<Conn> {
    let tools_dirty = Arc::new(AtomicBool::new(false));
    if cfg.is_http() {
        let (http_conn, caps) = http::start(name, cfg, tools_dirty.clone(), roots).await?;
        let conn =
            Conn { transport: Transport::Http(http_conn), tools_dirty, tools: std::sync::Mutex::new(vec![]), caps };
        if caps.tools {
            conn.set_tools(conn.list_tools().await?);
        }
        return Ok(conn);
    }
    let stdio_conn = stdio::start(cfg, policy, tools_dirty.clone(), roots).await?;
    let mut conn = Conn {
        transport: Transport::Stdio(stdio_conn),
        tools_dirty,
        tools: std::sync::Mutex::new(vec![]),
        caps: ServerCaps::default(),
    };
    match handshake(&conn).await {
        Ok((caps, tools)) => {
            conn.caps = caps;
            conn.set_tools(tools);
            Ok(conn)
        }
        Err(e) => match &mut conn.transport {
            Transport::Stdio(s) => Err(s.with_stderr(e).await),
            Transport::Http(_) => Err(e),
        },
    }
}

/// Parameters for `initialize`.
pub(super) fn initialize_params() -> Value {
    json!({
        "protocolVersion": VERSIONS[0],
        "capabilities": { "roots": { "listChanged": false } },
        "clientInfo": { "name": "construct", "version": env!("CARGO_PKG_VERSION") }
    })
}

/// Validate the server's `initialize` result and return `(version, caps)`.
pub(super) fn check_initialize(init: &Value) -> Result<(String, ServerCaps)> {
    let v = init["protocolVersion"].as_str().unwrap_or_default();
    ensure!(VERSIONS.contains(&v), "unsupported MCP protocol version {v:?} (construct speaks {})", VERSIONS.join(", "));
    let caps = |name: &str| init["capabilities"].get(name).is_some();
    Ok((v.to_string(), ServerCaps { tools: caps("tools"), resources: caps("resources"), prompts: caps("prompts") }))
}

/// `notifications/cancelled` message for an interrupted or timed-out request.
pub(super) fn cancel_msg(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0",
        "method": "notifications/cancelled",
        "params": { "requestId": id, "reason": "timed out or interrupted" }
    })
}

/// initialize, check the version, initialized, then every page of tools/list
/// if the server says it has tools.
async fn handshake(conn: &Conn) -> Result<(ServerCaps, Vec<Value>)> {
    let init = conn.request("initialize", initialize_params(), START_TIMEOUT).await?;
    let (_, caps) = check_initialize(&init)?;
    conn.notify("notifications/initialized").await?;
    if !caps.tools {
        return Ok((caps, Vec::new()));
    }
    Ok((caps, conn.list_tools().await?))
}
