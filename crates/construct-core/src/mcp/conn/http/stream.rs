//! SSE response streaming, background `GET` listener, header construction and
//! HTTP error helpers shared by Streamable HTTP and legacy HTTP+SSE (#520).
//!
//! The design choice: isolate the streaming/header plumbing here so
//! `conn/http.rs` focuses on the Streamable HTTP request/session lifecycle.

use super::{ACCEPT_POST, ACCEPT_SSE, HEADER_PROTOCOL_VERSION, HEADER_SESSION_ID, PostOutcome, Streamable};
use crate::config::McpServer;
use crate::mcp::conn::roots;
use crate::mcp::conn::sse::SseDecoder;
use crate::mcp::conn::{CANCEL_WRITE_TIMEOUT, START_TIMEOUT, cancel_msg};
use anyhow::{Context, Result, anyhow, bail};
use futures::StreamExt;
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

impl Streamable {
    pub(super) async fn send_cancel(self: &Arc<Self>, id: u64) {
        let _ = self.post_once(&cancel_msg(id), None, "notifications/cancelled", CANCEL_WRITE_TIMEOUT).await;
    }

    pub(super) async fn post_once(
        self: &Arc<Self>,
        msg: &Value,
        expect_id: Option<u64>,
        method: &str,
        idle: Duration,
    ) -> Result<PostOutcome> {
        let (sid, _proto) = self.session_snapshot();
        let send = |hdrs: HeaderMap| {
            let (sid, proto) = self.session_snapshot();
            let mut rb = self
                .client
                .post(&self.url)
                .headers(hdrs)
                .header(ACCEPT, ACCEPT_POST)
                .header(CONTENT_TYPE, "application/json");
            if let Some(ref s) = sid {
                rb = rb.header(HEADER_SESSION_ID, s);
            }
            if let Some(ref p) = proto {
                rb = rb.header(HEADER_PROTOCOL_VERSION, p);
            }
            rb.json(msg)
        };
        let hdrs = self.auth.headers();
        let sent_auth = hdrs.get(AUTHORIZATION).cloned();
        let res = tokio::time::timeout(idle, send(hdrs).send())
            .await
            .map_err(|_| anyhow!("{method} timed out after {}s with no response or progress", idle.as_secs()))?
            .with_context(|| format!("sending MCP HTTP {method}"))?;
        let mut res = res;
        if res.status() == StatusCode::UNAUTHORIZED
            && self.auth.refresh_on_401(&self.client, sent_auth.as_ref()).await?
        {
            res = tokio::time::timeout(idle, send(self.auth.headers()).send())
                .await
                .map_err(|_| anyhow!("{method} timed out after {}s with no response or progress", idle.as_secs()))?
                .with_context(|| format!("sending MCP HTTP {method} after OAuth refresh"))?;
        }
        let status = res.status();
        if status == StatusCode::NOT_FOUND && expect_id.is_some() && sid.is_some() {
            return Ok(PostOutcome::SessionExpired(sid));
        }
        if !status.is_success() {
            let body = read_error_body(res).await;
            return Ok(PostOutcome::HttpStatus(status, body));
        }
        if let Some(new_sid) = res.headers().get(HEADER_SESSION_ID).and_then(|v| v.to_str().ok()) {
            self.set_session_id(new_sid.to_string());
        }
        let Some(id) = expect_id else { return Ok(PostOutcome::Accepted) };
        if is_event_stream(res.headers()) {
            self.read_sse_response(res, id, method, idle).await.map(PostOutcome::Response)
        } else {
            let bytes = tokio::time::timeout(idle, res.bytes())
                .await
                .map_err(|_| anyhow!("{method} timed out after {}s reading response", idle.as_secs()))?
                .with_context(|| format!("reading MCP HTTP {method} response"))?;
            let parsed: Value = serde_json::from_slice(&bytes)
                .with_context(|| format!("invalid JSON in MCP HTTP {method} response"))?;
            self.extract_from_payload(parsed, id)
                .ok_or_else(|| anyhow!("{method}: JSON response did not contain id {id}"))
                .map(PostOutcome::Response)
        }
    }

    pub(super) async fn read_sse_response(
        self: &Arc<Self>,
        res: reqwest::Response,
        id: u64,
        method: &str,
        idle: Duration,
    ) -> Result<Value> {
        let mut stream = res.bytes_stream();
        let mut dec = SseDecoder::default();
        let mut deadline = tokio::time::Instant::now() + idle;
        loop {
            let next = tokio::time::timeout_at(deadline, stream.next())
                .await
                .map_err(|_| anyhow!("{method} timed out after {}s with no response or progress", idle.as_secs()))?;
            let (events, eof) = match next {
                Some(Ok(chunk)) => (dec.push(&chunk), false),
                Some(Err(e)) => return Err(anyhow!("reading MCP SSE stream for {method}: {e}")),
                None => (dec.finish(), true),
            };
            let mut got_progress = false;
            for ev in events {
                let Ok(v) = serde_json::from_str::<Value>(&ev.data) else { continue };
                let (matched, progress) = self.handle_sse_value(v, Some(id));
                if progress {
                    got_progress = true;
                }
                if let Some(resp) = matched {
                    return Ok(resp);
                }
            }
            if got_progress {
                deadline = tokio::time::Instant::now() + idle;
            }
            if eof {
                bail!("{method}: MCP SSE stream ended before answering");
            }
        }
    }

    pub(super) fn extract_from_payload(self: &Arc<Self>, payload: Value, expect_id: u64) -> Option<Value> {
        self.handle_sse_value(payload, Some(expect_id)).0
    }

    /// Process a JSON-RPC message or batch array from HTTP/SSE. Returns
    /// `(matching_response, saw_progress_for_expect_id)`.
    pub(super) fn handle_sse_value(self: &Arc<Self>, payload: Value, expect_id: Option<u64>) -> (Option<Value>, bool) {
        let items = match payload {
            Value::Array(arr) => arr,
            other => vec![other],
        };
        let mut matched = None;
        let mut progress = false;
        for v in items {
            match (v.get("method").and_then(Value::as_str), v.get("id")) {
                (Some(method), Some(req_id)) => {
                    let reply = roots::server_reply(method, req_id, &self.roots);
                    let me = self.clone();
                    tokio::spawn(async move {
                        let _ = me.post_once(&reply, None, "reply", START_TIMEOUT).await;
                    });
                }
                (Some("notifications/progress"), None) => {
                    if let Some(id) = expect_id
                        && v["params"]["progressToken"].as_u64() == Some(id)
                    {
                        progress = true;
                    }
                }
                (Some("notifications/tools/list_changed"), None) => {
                    self.tools_dirty.store(true, Ordering::Release);
                }
                (Some(_), None) => {}
                (None, Some(resp_id)) => {
                    if let Some(want) = expect_id
                        && resp_id.as_u64() == Some(want)
                    {
                        matched = Some(v);
                    }
                }
                (None, None) => {}
            }
        }
        (matched, progress)
    }

    /// Optional background `GET <url>` SSE listener for server-initiated
    /// notifications (`notifications/tools/list_changed`, `ping`). Silently
    /// exits when the server does not offer a GET stream (e.g. HTTP 405).
    pub(super) fn spawn_listener(self: &Arc<Self>) {
        let me = self.clone();
        let handle = tokio::spawn(async move {
            let (sid, proto) = me.session_snapshot();
            let mut rb = me.client.get(&me.url).headers(me.auth.headers()).header(ACCEPT, ACCEPT_SSE);
            if let Some(ref s) = sid {
                rb = rb.header(HEADER_SESSION_ID, s);
            }
            if let Some(ref p) = proto {
                rb = rb.header(HEADER_PROTOCOL_VERSION, p);
            }
            let Ok(Ok(res)) = tokio::time::timeout(START_TIMEOUT, rb.send()).await else { return };
            if !res.status().is_success() || !is_event_stream(res.headers()) {
                return;
            }
            let mut stream = res.bytes_stream();
            let mut dec = SseDecoder::default();
            while let Some(Ok(chunk)) = stream.next().await {
                for ev in dec.push(&chunk) {
                    if let Ok(v) = serde_json::from_str::<Value>(&ev.data) {
                        me.handle_sse_value(v, None);
                    }
                }
            }
            for ev in dec.finish() {
                if let Ok(v) = serde_json::from_str::<Value>(&ev.data) {
                    me.handle_sse_value(v, None);
                }
            }
        });
        self.set_listener(handle);
    }
}

pub(super) struct CancelGuard {
    id: u64,
    pub(super) active: bool,
    conn: Arc<Streamable>,
}

impl CancelGuard {
    pub(super) fn new(id: u64, active: bool, conn: Arc<Streamable>) -> Self {
        Self { id, active, conn }
    }
}

impl Drop for CancelGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let id = self.id;
        let conn = self.conn.clone();
        if let Ok(h) = tokio::runtime::Handle::try_current() {
            h.spawn(async move { conn.send_cancel(id).await });
        }
    }
}

pub(super) fn build_headers(cfg: &McpServer) -> Result<HeaderMap> {
    let mut map = HeaderMap::new();
    for (k, v) in &cfg.headers {
        let name = HeaderName::from_bytes(k.as_bytes()).with_context(|| format!("invalid MCP header name {k:?}"))?;
        let mut val = HeaderValue::from_str(v).with_context(|| format!("invalid MCP header value for {k:?}"))?;
        val.set_sensitive(true);
        map.insert(name, val);
    }
    if let Some(secret_name) = cfg.bearer_secret.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let token = crate::secrets::optional(secret_name).ok_or_else(|| {
            anyhow!(
                "MCP bearer_secret {secret_name:?} is not set; store it with `construct secrets set {secret_name}` or export it in the environment"
            )
        })?;
        let mut val = HeaderValue::from_str(&format!("Bearer {token}"))
            .with_context(|| format!("invalid characters in bearer_secret {secret_name:?}"))?;
        val.set_sensitive(true);
        map.insert(AUTHORIZATION, val);
    }
    Ok(map)
}

pub(super) fn is_event_stream(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|ct| ct.split(';').next())
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/event-stream"))
}

pub(super) fn extract_result(method: &str, v: Value) -> Result<Value> {
    if let Some(e) = v.get("error") {
        bail!("{method}: {}", e["message"].as_str().unwrap_or(&e.to_string()));
    }
    Ok(v["result"].clone())
}

pub(super) async fn read_error_body(res: reqwest::Response) -> String {
    match tokio::time::timeout(Duration::from_secs(2), res.bytes()).await {
        Ok(Ok(bytes)) => {
            let text = String::from_utf8_lossy(&bytes);
            crate::text::head(text.trim(), 512).to_string()
        }
        _ => String::new(),
    }
}

pub(super) fn http_error(method: &str, status: StatusCode, body: &str) -> anyhow::Error {
    if body.is_empty() {
        anyhow!("MCP HTTP {method} failed with {status}")
    } else {
        anyhow!("MCP HTTP {method} failed with {status}: {body}")
    }
}
