//! Remote MCP transport over Streamable HTTP (protocol 2025-11-25 / 2025-06-18
//! / 2025-03-26) with automatic fallback to legacy HTTP+SSE (2024-11-05) when
//! the server rejects the initial `POST` with 400, 404 or 405 (#520).
//!
//! The design choice: Streamable HTTP keeps one `reqwest::Client` (built
//! through `crate::http`) with per-request `Mcp-Session-Id` and
//! `MCP-Protocol-Version` headers, handles both `application/json` and
//! `text/event-stream` responses, transparently re-initializes once on an
//! expired `404` session behind a single `reinit` lock, and opens an optional
//! background `GET` SSE listener (quietly ignored when the server returns 405).

use super::{Root, START_TIMEOUT, ServerCaps, check_initialize, initialize_params};
use crate::config::McpServer;
use anyhow::{Context, Result, anyhow, bail};
use reqwest::StatusCode;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

mod legacy;
mod stream;

use stream::{CancelGuard, build_headers, extract_result, http_error};

const HEADER_SESSION_ID: &str = "mcp-session-id";
const HEADER_PROTOCOL_VERSION: &str = "mcp-protocol-version";
const ACCEPT_POST: &str = "application/json, text/event-stream";
const ACCEPT_SSE: &str = "text/event-stream";
const DELETE_TIMEOUT: Duration = Duration::from_secs(1);

pub(super) struct HttpConn(Mode);

enum Mode {
    Streamable(Arc<Streamable>),
    Legacy(legacy::LegacySse),
}

impl HttpConn {
    pub(super) fn alive(&self) -> bool {
        match &self.0 {
            Mode::Streamable(_) => true,
            Mode::Legacy(l) => l.alive(),
        }
    }

    pub(super) async fn request(&self, method: &str, params: Value, idle: Duration) -> Result<Value> {
        match &self.0 {
            Mode::Streamable(s) => s.request(method, params, idle).await,
            Mode::Legacy(l) => l.request(method, params, idle).await,
        }
    }

    pub(super) async fn notify(&self, method: &str) -> Result<()> {
        match &self.0 {
            Mode::Streamable(s) => s.notify(method).await,
            Mode::Legacy(l) => l.notify(method).await,
        }
    }

    pub(super) async fn shutdown(self) {
        match self.0 {
            Mode::Streamable(s) => s.shutdown().await,
            Mode::Legacy(l) => l.shutdown(),
        }
    }
}

#[derive(Default)]
struct Session {
    id: Option<String>,
    protocol: Option<String>,
    listener: Option<JoinHandle<()>>,
}

pub(super) struct Streamable {
    pub(super) client: reqwest::Client,
    pub(super) url: String,
    pub(super) auth: Arc<crate::mcp::oauth::HttpAuth>,
    pub(super) roots: Arc<Vec<Root>>,
    session: StdMutex<Session>,
    reinit: Mutex<()>,
    next: AtomicU64,
    pub(super) tools_dirty: Arc<AtomicBool>,
}

impl Drop for Streamable {
    fn drop(&mut self) {
        if let Some(h) = self.session.lock().unwrap_or_else(|e| e.into_inner()).listener.take() {
            h.abort();
        }
    }
}

/// Start an HTTP MCP connection: try Streamable HTTP first; if the initial
/// `POST` gets 400, 404 or 405, fall back to legacy HTTP+SSE (`GET` for the
/// `endpoint` event, then `POST` messages there).
pub(super) async fn start(
    name: &str,
    cfg: &McpServer,
    tools_dirty: Arc<AtomicBool>,
    roots: Arc<Vec<Root>>,
) -> Result<(HttpConn, ServerCaps)> {
    let client = crate::http::build(
        crate::http::engine().connect_timeout(Duration::from_secs(20)).pool_idle_timeout(Duration::from_secs(90)),
    )?;
    let base = build_headers(cfg)?;
    let auth = Arc::new(crate::mcp::oauth::HttpAuth::new(&client, name, cfg, base).await?);
    let url = cfg.url.trim().to_string();
    let streamable = Arc::new(Streamable {
        client: client.clone(),
        url: url.clone(),
        auth: auth.clone(),
        session: StdMutex::new(Session::default()),
        reinit: Mutex::new(()),
        next: AtomicU64::new(1),
        tools_dirty: tools_dirty.clone(),
        roots: roots.clone(),
    });
    match streamable.initialize_once().await {
        Ok(caps) => {
            streamable.spawn_listener();
            Ok((HttpConn(Mode::Streamable(streamable)), caps))
        }
        Err(InitError::FallbackLegacy(status)) => {
            let (legacy, caps) = legacy::connect(client, url, auth.headers(), tools_dirty, roots.clone())
                .await
                .with_context(|| format!("Streamable HTTP returned {status} and legacy HTTP+SSE fallback failed"))?;
            Ok((HttpConn(Mode::Legacy(legacy)), caps))
        }
        Err(InitError::Other(e)) => Err(e),
    }
}

enum InitError {
    FallbackLegacy(StatusCode),
    Other(anyhow::Error),
}

pub(super) enum PostOutcome {
    Response(Value),
    Accepted,
    SessionExpired(Option<String>),
    HttpStatus(StatusCode, String),
}

impl Streamable {
    pub(super) fn session_snapshot(&self) -> (Option<String>, Option<String>) {
        let s = self.session.lock().unwrap_or_else(|e| e.into_inner());
        (s.id.clone(), s.protocol.clone())
    }

    pub(super) fn set_session_id(&self, sid: String) {
        self.session.lock().unwrap_or_else(|e| e.into_inner()).id = Some(sid);
    }

    pub(super) fn set_listener(&self, handle: JoinHandle<()>) {
        let mut s = self.session.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(old) = s.listener.replace(handle) {
            old.abort();
        }
    }

    async fn initialize_once(self: &Arc<Self>) -> std::result::Result<ServerCaps, InitError> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let msg = json!({ "jsonrpc": "2.0", "id": id, "method": "initialize", "params": initialize_params() });
        let outcome = self.post_once(&msg, Some(id), "initialize", START_TIMEOUT).await.map_err(InitError::Other)?;
        let resp = match outcome {
            PostOutcome::Response(v) => v,
            PostOutcome::HttpStatus(status, _)
                if matches!(
                    status,
                    StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
                ) =>
            {
                return Err(InitError::FallbackLegacy(status));
            }
            PostOutcome::HttpStatus(status, body) => {
                return Err(InitError::Other(http_error("initialize", status, &body)));
            }
            PostOutcome::SessionExpired(_) | PostOutcome::Accepted => {
                return Err(InitError::Other(anyhow!("initialize returned no JSON-RPC response")));
            }
        };
        let result = extract_result("initialize", resp).map_err(InitError::Other)?;
        let (version, caps) = check_initialize(&result).map_err(InitError::Other)?;
        self.session.lock().unwrap_or_else(|e| e.into_inner()).protocol = Some(version);
        self.notify("notifications/initialized").await.map_err(InitError::Other)?;
        Ok(caps)
    }

    async fn reinitialize(self: &Arc<Self>, expired_sid: Option<String>) -> Result<()> {
        let _guard = self.reinit.lock().await;
        {
            let mut s = self.session.lock().unwrap_or_else(|e| e.into_inner());
            if s.id != expired_sid {
                return Ok(());
            }
            s.id = None;
            s.protocol = None;
            if let Some(h) = s.listener.take() {
                h.abort();
            }
        }
        self.initialize_once().await.map_err(|e| match e {
            InitError::Other(err) => err,
            InitError::FallbackLegacy(s) => anyhow!("re-initialize returned HTTP {s}"),
        })?;
        self.spawn_listener();
        self.tools_dirty.store(true, Ordering::Release);
        Ok(())
    }

    async fn request(self: &Arc<Self>, method: &str, mut params: Value, idle: Duration) -> Result<Value> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        if method == "tools/call" {
            params["_meta"] = json!({ "progressToken": id });
        }
        let msg = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let mut cancel_guard = CancelGuard::new(id, method != "initialize", self.clone());
        let mut retried = false;
        loop {
            match self.post_once(&msg, Some(id), method, idle).await {
                Ok(PostOutcome::Response(v)) => {
                    cancel_guard.active = false;
                    return extract_result(method, v);
                }
                Ok(PostOutcome::SessionExpired(expired_sid)) if !retried => {
                    retried = true;
                    self.reinitialize(expired_sid).await.context("re-initializing expired MCP HTTP session")?;
                }
                Ok(PostOutcome::SessionExpired(_)) => {
                    cancel_guard.active = false;
                    bail!("{method}: MCP HTTP session expired again after re-initialize");
                }
                Ok(PostOutcome::HttpStatus(status, body)) => {
                    cancel_guard.active = false;
                    return Err(http_error(method, status, &body));
                }
                Ok(PostOutcome::Accepted) => {
                    cancel_guard.active = false;
                    bail!("{method}: server accepted request without returning a response");
                }
                Err(e) => {
                    if cancel_guard.active {
                        cancel_guard.active = false;
                        self.send_cancel(id).await;
                    }
                    return Err(e);
                }
            }
        }
    }

    async fn notify(self: &Arc<Self>, method: &str) -> Result<()> {
        let msg = json!({ "jsonrpc": "2.0", "method": method });
        match self.post_once(&msg, None, method, START_TIMEOUT).await? {
            PostOutcome::Accepted | PostOutcome::Response(_) => Ok(()),
            PostOutcome::SessionExpired(_) => bail!("{method}: MCP HTTP session expired"),
            PostOutcome::HttpStatus(status, body) => Err(http_error(method, status, &body)),
        }
    }

    async fn shutdown(self: Arc<Self>) {
        let (sid, proto) = {
            let mut s = self.session.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(h) = s.listener.take() {
                h.abort();
            }
            (s.id.take(), s.protocol.clone())
        };
        let Some(sid) = sid else { return };
        let mut rb = self.client.delete(&self.url).headers(self.auth.headers()).header(HEADER_SESSION_ID, sid);
        if let Some(p) = proto {
            rb = rb.header(HEADER_PROTOCOL_VERSION, p);
        }
        let _ = tokio::time::timeout(DELETE_TIMEOUT, rb.send()).await;
    }
}
