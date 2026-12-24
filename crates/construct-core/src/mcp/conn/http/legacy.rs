//! Legacy MCP HTTP+SSE transport fallback (protocol 2024-11-05, #520): open
//! `GET <url>` (`Accept: text/event-stream`), read the `endpoint` event that
//! names the `POST` message URL, then send JSON-RPC requests via `POST` and
//! receive responses/notifications on the SSE stream.
//!
//! The design choice: reuse the same `State`/`Waiter` id-multiplexing and
//! progress-reset timeout model as stdio, so cancellation, progress and
//! `notifications/tools/list_changed` behave identically.

use super::ACCEPT_SSE;
use super::stream::{extract_result, http_error, is_event_stream, read_error_body};
use crate::mcp::conn::roots;
use crate::mcp::conn::sse::SseDecoder;
use crate::mcp::conn::{
    CANCEL_WRITE_TIMEOUT, Root, START_TIMEOUT, ServerCaps, State, Waiter, cancel_msg, check_initialize,
    initialize_params,
};
use anyhow::{Context, Result, anyhow, bail};
use futures::StreamExt;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;

pub(super) struct LegacySse {
    client: reqwest::Client,
    post_url: String,
    headers: HeaderMap,
    state: Arc<State>,
    next: AtomicU64,
    reader: Option<JoinHandle<()>>,
}

impl Drop for LegacySse {
    fn drop(&mut self) {
        if let Some(h) = self.reader.take() {
            h.abort();
        }
        self.state.close();
    }
}

/// Open `GET <url>` as an SSE stream, await the `endpoint` event, start the
/// background reader task, and perform `initialize` + `notifications/initialized`.
pub(super) async fn connect(
    client: reqwest::Client,
    url: String,
    headers: HeaderMap,
    tools_dirty: Arc<AtomicBool>,
    roots: Arc<Vec<Root>>,
) -> Result<(LegacySse, ServerCaps)> {
    let base = reqwest::Url::parse(&url).with_context(|| format!("parsing MCP URL {url:?}"))?;
    let res = tokio::time::timeout(
        START_TIMEOUT,
        client.get(&url).headers(headers.clone()).header(ACCEPT, ACCEPT_SSE).send(),
    )
    .await
    .map_err(|_| anyhow!("MCP legacy SSE connect timed out after {}s", START_TIMEOUT.as_secs()))?
    .context("opening MCP legacy SSE stream")?;
    let status = res.status();
    if !status.is_success() {
        let body = read_error_body(res).await;
        return Err(http_error("GET SSE", status, &body));
    }
    if !is_event_stream(res.headers()) {
        bail!("MCP legacy SSE endpoint did not return text/event-stream");
    }
    let mut stream = res.bytes_stream();
    let mut dec = SseDecoder::default();
    let deadline = tokio::time::Instant::now() + START_TIMEOUT;
    let mut post_url = None;
    let mut early_events = Vec::new();
    while post_url.is_none() {
        let next = tokio::time::timeout_at(deadline, stream.next())
            .await
            .map_err(|_| anyhow!("timed out waiting for MCP legacy SSE `endpoint` event"))?;
        let Some(chunk) = next else {
            bail!("MCP legacy SSE stream closed before sending `endpoint` event");
        };
        let chunk = chunk.context("reading MCP legacy SSE endpoint event")?;
        for ev in dec.push(&chunk) {
            if ev.event.as_deref() == Some("endpoint") {
                let raw = ev.data.trim();
                let resolved = base.join(raw).with_context(|| format!("resolving SSE endpoint {raw:?}"))?;
                post_url = Some(resolved.to_string());
            } else {
                early_events.push(ev);
            }
        }
    }
    let post_url = post_url.ok_or_else(|| anyhow!("missing SSE endpoint"))?;
    let state = Arc::new(State::default());
    let reader = {
        let (client, post_url, headers, state, tools_dirty) =
            (client.clone(), post_url.clone(), headers.clone(), state.clone(), tools_dirty);
        tokio::spawn(async move {
            for ev in early_events {
                dispatch_event(&client, &post_url, &headers, &state, &tools_dirty, &roots, &ev.data);
            }
            while let Some(Ok(chunk)) = stream.next().await {
                for ev in dec.push(&chunk) {
                    dispatch_event(&client, &post_url, &headers, &state, &tools_dirty, &roots, &ev.data);
                }
            }
            for ev in dec.finish() {
                dispatch_event(&client, &post_url, &headers, &state, &tools_dirty, &roots, &ev.data);
            }
            state.close();
        })
    };
    let conn = LegacySse { client, post_url, headers, state, next: AtomicU64::new(1), reader: Some(reader) };
    let init = conn.request("initialize", initialize_params(), START_TIMEOUT).await?;
    let (_, caps) = check_initialize(&init)?;
    conn.notify("notifications/initialized").await?;
    Ok((conn, caps))
}

fn dispatch_event(
    client: &reqwest::Client,
    post_url: &str,
    headers: &HeaderMap,
    state: &Arc<State>,
    tools_dirty: &Arc<AtomicBool>,
    roots: &Arc<Vec<Root>>,
    data: &str,
) {
    let Ok(payload) = serde_json::from_str::<Value>(data) else { return };
    let items = match payload {
        Value::Array(arr) => arr,
        other => vec![other],
    };
    for v in items {
        match (v.get("method").and_then(Value::as_str), v.get("id")) {
            (Some(method), Some(id)) => {
                let reply = roots::server_reply(method, id, roots);
                let (c, u, h) = (client.clone(), post_url.to_string(), headers.clone());
                tokio::spawn(async move {
                    let _ = post_msg(&c, &u, &h, &reply, START_TIMEOUT).await;
                });
            }
            (Some("notifications/progress"), None) => {
                if let Some(id) = v["params"]["progressToken"].as_u64() {
                    state.progress(id);
                }
            }
            (Some("notifications/tools/list_changed"), None) => {
                tools_dirty.store(true, Ordering::Release);
            }
            (Some(_), None) => {}
            (None, Some(id)) => {
                if let Some(w) = id.as_u64().and_then(|id| state.take(id)) {
                    let _ = w.tx.send(v);
                }
            }
            (None, None) => {}
        }
    }
}

async fn post_msg(
    client: &reqwest::Client,
    url: &str,
    headers: &HeaderMap,
    msg: &Value,
    idle: Duration,
) -> Result<reqwest::Response> {
    let res = tokio::time::timeout(
        idle,
        client.post(url).headers(headers.clone()).header(CONTENT_TYPE, "application/json").json(msg).send(),
    )
    .await
    .map_err(|_| anyhow!("MCP HTTP POST timed out after {}s", idle.as_secs()))?
    .context("sending MCP legacy HTTP POST")?;
    let status = res.status();
    if !status.is_success() {
        let body = read_error_body(res).await;
        return Err(http_error("POST", status, &body));
    }
    Ok(res)
}

impl LegacySse {
    pub(super) fn alive(&self) -> bool {
        !self.state.lock().dead
    }

    pub(super) async fn request(&self, method: &str, mut params: Value, idle: Duration) -> Result<Value> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = oneshot::channel();
        let progress = Arc::new(Notify::new());
        if !self.state.insert(id, Waiter { tx, progress: progress.clone() }) {
            bail!("MCP SSE server closed");
        }
        let mut guard = LegacyGuard {
            id,
            active: method != "initialize",
            state: self.state.clone(),
            client: self.client.clone(),
            post_url: self.post_url.clone(),
            headers: self.headers.clone(),
        };
        if method == "tools/call" {
            params["_meta"] = json!({ "progressToken": id });
        }
        let msg = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let res = post_msg(&self.client, &self.post_url, &self.headers, &msg, idle).await?;
        // Some legacy servers reply inline on 200 JSON instead of on the SSE stream.
        if res.status() == reqwest::StatusCode::OK
            && res
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|ct| ct.contains("application/json"))
            && let Ok(bytes) = res.bytes().await
            && let Ok(v) = serde_json::from_slice::<Value>(&bytes)
            && v.get("id").and_then(Value::as_u64) == Some(id)
        {
            guard.active = false;
            self.state.take(id);
            return extract_result(method, v);
        }
        let v = loop {
            tokio::select! {
                r = &mut rx => break r.map_err(|_| {
                    guard.active = false;
                    anyhow!("MCP SSE server closed")
                })?,
                _ = progress.notified() => continue,
                _ = tokio::time::sleep(idle) => {
                    guard.active = false;
                    let _ = post_msg(&self.client, &self.post_url, &self.headers, &cancel_msg(id), CANCEL_WRITE_TIMEOUT).await;
                    bail!("{method} timed out after {}s with no response or progress", idle.as_secs());
                }
            }
        };
        guard.active = false;
        extract_result(method, v)
    }

    pub(super) async fn notify(&self, method: &str) -> Result<()> {
        post_msg(
            &self.client,
            &self.post_url,
            &self.headers,
            &json!({ "jsonrpc": "2.0", "method": method }),
            START_TIMEOUT,
        )
        .await?;
        Ok(())
    }

    pub(super) fn shutdown(mut self) {
        if let Some(h) = self.reader.take() {
            h.abort();
        }
        self.state.close();
    }
}

struct LegacyGuard {
    id: u64,
    active: bool,
    state: Arc<State>,
    client: reqwest::Client,
    post_url: String,
    headers: HeaderMap,
}

impl Drop for LegacyGuard {
    fn drop(&mut self) {
        self.state.take(self.id);
        if !self.active || self.state.lock().dead {
            return;
        }
        let (c, u, h, msg) = (self.client.clone(), self.post_url.clone(), self.headers.clone(), cancel_msg(self.id));
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn(async move {
                let _ = post_msg(&c, &u, &h, &msg, CANCEL_WRITE_TIMEOUT).await;
            });
        }
    }
}
