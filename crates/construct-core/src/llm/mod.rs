//! A streaming client for any OpenAI-compatible `/chat/completions` endpoint.
//! Hand-rolled SSE parsing keeps the dependency tree small and lets us see
//! every byte: reasoning deltas, tool-call fragments, and the final usage.
//! Provider quirks never live here: `dialect` shapes the body, `usage` reads
//! any provider's accounting.

pub mod catalog;
pub mod deck;
pub mod dialect;
pub mod discover;
mod fork;
pub mod image;
mod learned;
mod loop_detect;
pub(crate) mod markup;
mod message;
pub mod notes;
pub mod overlay;
mod request;
mod retry;
mod stream;
mod switch;
mod think;
mod usage;

pub use crate::config::Effort;
pub use dialect::{EffortRejected, Provider};
pub use image::ImageRef;
pub use loop_detect::THINKING_LOOP;
pub use message::{FunctionCall, Message, Part, ToolCall};
pub use request::Request;
pub use usage::Usage;

use crate::endpoint::Endpoint;
use anyhow::{Context, Result, bail};
use futures::StreamExt;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub enum Delta {
    Text(String),
    Reasoning(String),
    /// A tool call's name is known; its arguments are still streaming.
    ToolStarted {
        name: String,
    },
    /// The response stream has opened (first byte from the endpoint).
    Opened,
}

#[derive(Debug, Clone)]
pub struct Completion {
    pub message: Message,
    pub usage: Usage,
    pub finish_reason: String,
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    pub base_url: String,
    pub api_key: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub provider: Provider,
    prefix: String, // `Endpoint::error_prefix`, before every error
    /// How long a request may wait for its first bytes, and how long the
    /// stream may then go quiet, before the call fails.
    first_byte: Duration,
    idle: Duration,
    /// Optional wire fields this server rejected with 400 (sticky-off).
    learned: Arc<learned::Learned>,
}

impl Client {
    pub fn new(ep: &Endpoint, api_key: Option<String>) -> Result<Self> {
        let http = crate::http::build(
            crate::http::engine()
                .connect_timeout(Duration::from_secs(20))
                .pool_idle_timeout(Duration::from_secs(90))
                .tcp_nodelay(true),
        )?;
        Ok(Self {
            http,
            base_url: ep.base_url.clone(),
            api_key,
            headers: ep.headers.clone(),
            provider: Provider::of(ep),
            prefix: ep.error_prefix(),
            first_byte: ep.first_byte_timeout(),
            idle: ep.idle_timeout(),
            learned: Arc::new(learned::Learned::default()),
        })
    }

    /// Open a connection to the endpoint ahead of the first request so the
    /// TLS handshake is off the critical path.
    pub fn warm(&self) {
        let http = self.http.clone();
        let url = retry::endpoint_url(&self.base_url, "models");
        let key = self.api_key.clone();
        tokio::spawn(async move {
            // HEAD: the connection is the point, not OpenRouter's model list.
            let mut rb = http.head(url).timeout(Duration::from_secs(10));
            if let Some(k) = key {
                rb = rb.bearer_auth(k);
            }
            let _ = rb.send().await.map(|r| r.bytes());
        });
    }

    /// A call whose notes nobody reads; the agent loop uses [`Client::stream_body`].
    pub async fn stream(&self, req: Request<'_>, tx: Option<&mpsc::UnboundedSender<Delta>>) -> Result<Completion> {
        let mut c = self.stream_body(self.body(&req), tx, &mut notes::Discard).await?;
        c.message.restore_markup();
        Ok(c)
    }

    /// The request body exactly as it goes on the wire, shaped for this
    /// endpoint's provider.
    pub fn body(&self, req: &Request<'_>) -> Vec<u8> {
        let mut body = dialect::standard_body(req);
        self.provider.shape(req.model, req.effort, &mut body);
        self.learned.apply(&mut body);
        serde_json::to_vec(&body).unwrap_or_default()
    }

    /// Stream a request already serialized with [`Client::body`], so the caller can
    /// record its size without serializing it twice. What went wrong without
    /// failing the call (retries, skipped chunks, a cut stream) goes to `notes`.
    pub async fn stream_body(
        &self,
        body: Vec<u8>,
        tx: Option<&mpsc::UnboundedSender<Delta>>,
        notes: &mut dyn notes::Notes,
    ) -> Result<Completion> {
        // Counted once, before any retry: a refused call never goes upstream.
        let ticket = crate::budget::admit_local()
            .map_err(|s| anyhow::anyhow!("{}model budget: {s} ([budget] in config.toml)", self.prefix))?;
        let done = self.stream_inner(body, tx, notes).await;
        let (tokens, usd) =
            done.as_ref().map_or((0, None), |c| (c.usage.prompt_tokens + c.usage.completion_tokens, c.usage.cost));
        ticket.settle(tokens, usd);
        done
    }

    async fn stream_inner(
        &self,
        mut body: Vec<u8>,
        tx: Option<&mpsc::UnboundedSender<Delta>>,
        notes: &mut dyn notes::Notes,
    ) -> Result<Completion> {
        let mut attempt = 0u32;
        let mut stream_retries = 0u32;
        let mut opened = false;
        'outer: loop {
            let (resp, first_deadline) = loop {
                let first_deadline = tokio::time::Instant::now() + self.first_byte;
                let mut rb = self
                    .http
                    .post(retry::endpoint_url(&self.base_url, "chat/completions"))
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(body.clone());
                if let Some(k) = &self.api_key {
                    rb = rb.bearer_auth(k);
                }
                for (k, v) in &self.headers {
                    rb = rb.header(k, v);
                }
                let Ok(res) = tokio::time::timeout_at(first_deadline, rb.send()).await else {
                    bail!(
                        "{}model endpoint sent no response in {}s ([provider] first_byte_timeout)",
                        self.prefix,
                        self.first_byte.as_secs()
                    );
                };
                let r = match res {
                    Ok(r) => r,
                    Err(e) => {
                        if (e.is_connect() || e.is_timeout()) && attempt < 4 {
                            attempt += 1;
                            notes.record(notes::RETRY, if e.is_timeout() { "timeout" } else { "connect error" });
                            tokio::time::sleep(Duration::from_millis(retry::backoff_ms(
                                attempt,
                                None,
                                retry::jitter_seed(),
                            )))
                            .await;
                            continue;
                        }
                        return Err(e).with_context(|| format!("{}model request failed", self.prefix));
                    }
                };
                let status = r.status();
                if status.is_success() {
                    break (r, first_deadline);
                }
                let retry_after_ms = retry::parse_retry_after_ms(r.headers(), SystemTime::now());
                let approval = r.headers().get("x-deck-approval").and_then(|v| v.to_str().ok()).map(str::to_string);
                let Ok(text) = tokio::time::timeout_at(first_deadline, r.text()).await else {
                    bail!(
                        "{}model endpoint returned {status} but its error body did not finish in {}s ([provider] first_byte_timeout)",
                        self.prefix,
                        self.first_byte.as_secs()
                    );
                };
                let text = text.with_context(|| {
                    format!("{}model endpoint returned {status} with an unreadable error body", self.prefix)
                })?;
                let denial = deck::Denial::parse(status.as_u16(), approval.as_deref(), &text);
                let retryable = denial.as_ref().is_some_and(deck::Denial::retryable)
                    || (denial.is_none() && retry::retryable_status(status.as_u16(), &text));
                if retryable && attempt < 4 {
                    attempt += 1;
                    notes.record(notes::RETRY, &format!("status {status}"));
                    let wait = retry::backoff_ms(attempt, retry_after_ms, retry::jitter_seed());
                    tokio::time::sleep(Duration::from_millis(wait)).await;
                    continue;
                }
                if status.as_u16() == 400 {
                    if let Some((p, retry_body)) = self.learned.learn_from_400(&body, &text) {
                        notes.record(notes::PARAM_REJECTED, &format!("{p}: {}", crate::text::truncate(&text, 200)));
                        body = retry_body;
                        continue;
                    }
                    if let Some(p) = notes::PARAMS.iter().find(|p| text.contains(**p)) {
                        notes.record(notes::PARAM_REJECTED, &format!("{p}: {}", crate::text::truncate(&text, 200)));
                    }
                }
                if let Some(d) = denial {
                    let d = anyhow::Error::new(d);
                    return Err(if self.prefix.is_empty() { d } else { d.context(self.prefix.clone()) });
                }
                let message =
                    format!("{}model endpoint returned {status}: {}", self.prefix, crate::text::truncate(&text, 600));
                if let Some(e) = EffortRejected::of(status.as_u16(), &text, message.clone()) {
                    return Err(e.into());
                }
                bail!(message);
            };
            if !opened && let Some(tx) = tx {
                opened = true;
                let _ = tx.send(Delta::Opened);
            }

            let prefilled_think = self.provider.prefilled_think && !stream::thinking_disabled(&body);
            let mut acc = stream::Accumulator::new(prefilled_think);
            let mut sse = stream::Sse::default();
            let mut stream = resp.bytes_stream();
            let (mut deadline, mut started) = (first_deadline, false);
            let done = 'read: loop {
                let Ok(next) = tokio::time::timeout_at(deadline, stream.next()).await else {
                    if !started && !acc.has_output() && retry::stream_retry(&mut stream_retries, notes).await {
                        continue 'outer;
                    }
                    let (what, knob) =
                        if !started { (self.first_byte, "first_byte_timeout") } else { (self.idle, "idle_timeout") };
                    bail!("{}model stream stalled: nothing for {}s ([provider] {knob})", self.prefix, what.as_secs());
                };
                let Some(chunk) = next else {
                    break 'read sse.finish().map(|data| acc.data(&data, tx, notes)).transpose()?.unwrap_or(false);
                };
                (deadline, started) = (tokio::time::Instant::now() + self.idle, true);
                let chunk = match chunk {
                    Ok(c) => c,
                    Err(e) => {
                        if !acc.has_output() && retry::stream_retry(&mut stream_retries, notes).await {
                            continue 'outer;
                        }
                        return Err(e).context("model stream interrupted");
                    }
                };
                for data in sse.push(&chunk) {
                    if acc.data(&data, tx, notes)? {
                        break 'read true;
                    }
                }
            };
            if !done && !acc.finished() {
                notes.record(notes::TRUNCATED, "stream ended without a finish reason or [DONE]");
            }
            let c = acc.finish()?;
            if c.finish_reason == "length" && !c.message.tool_calls.is_empty() {
                notes.record(
                    notes::TRUNCATED,
                    &format!("length cutoff with {} tool call(s)", c.message.tool_calls.len()),
                );
            }
            return Ok(c);
        } // 'outer
    }

    /// One non-streaming completion; used by the learning pass.
    pub async fn complete(&self, req: Request<'_>) -> Result<Completion> {
        self.stream(req, None).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::endpoint::ProviderConfig;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[derive(Default)]
    struct VecNotes(Vec<(String, String)>);
    impl notes::Notes for VecNotes {
        fn record(&mut self, kind: notes::Kind, detail: &str) {
            self.0.push((kind.name.to_string(), detail.to_string()));
        }
    }
    fn retry_count(n: &VecNotes) -> usize {
        n.0.iter().filter(|(k, _)| k == "retry").count()
    }

    struct Resp {
        status: &'static str,
        headers: &'static str,
        body: Option<Vec<u8>>,
        /// Close after headers/body even though Content-Length says more.
        close_early: bool,
        /// Declared Content-Length override (0 = actual body length).
        declared_len: usize,
    }
    fn sse(text: &str) -> Vec<u8> {
        format!(
            "data: {{\"choices\":[{{\"delta\":{{\"content\":{}}}}}, {{\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n",
            serde_json::to_string(text).unwrap()
        )
        .into_bytes()
    }
    fn ok_sse(text: &str) -> Resp {
        Resp {
            status: "200 OK",
            headers: "Content-Type: text/event-stream\r\n",
            body: Some(sse(text)),
            close_early: false,
            declared_len: 0,
        }
    }

    async fn serve(responses: Vec<Resp>) -> (u16, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let lines = Arc::new(Mutex::new(Vec::new()));
        let seen = lines.clone();
        tokio::spawn(async move {
            for resp in responses {
                let Ok((mut sock, _)) = listener.accept().await else { return };
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let header_end = loop {
                    match sock.read(&mut tmp).await {
                        Ok(0) | Err(_) => break None,
                        Ok(n) => {
                            buf.extend_from_slice(&tmp[..n]);
                            if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                break Some(p + 4);
                            }
                        }
                    }
                };
                let Some(end) = header_end else { continue };
                let head = String::from_utf8_lossy(&buf[..end]).to_string();
                seen.lock().unwrap().push(head.lines().next().unwrap_or("").to_string());
                let need = head
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("content-length:"))
                    .and_then(|l| l.split_once(':').and_then(|(_, v)| v.trim().parse::<usize>().ok()))
                    .unwrap_or(0)
                    .saturating_sub(buf.len().saturating_sub(end));
                let mut got = 0;
                while got < need {
                    match sock.read(&mut tmp).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => got += n,
                    }
                }
                let len =
                    if resp.declared_len > 0 { resp.declared_len } else { resp.body.as_ref().map_or(0, |b| b.len()) };
                let hdr = format!(
                    "HTTP/1.1 {}\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    resp.status, resp.headers, len
                );
                let _ = sock.write_all(hdr.as_bytes()).await;
                let _ = sock.flush().await;
                if let Some(b) = &resp.body {
                    let _ = sock.write_all(b).await;
                    let _ = sock.flush().await;
                }
                if !resp.close_early {
                    // Drain any remaining body expectation is already handled; close normally.
                }
            }
        });
        (port, lines)
    }

    fn client_for(base: &str) -> Client {
        let ep = crate::endpoint::Endpoint::declared(base, "", BTreeMap::new(), ProviderConfig::default());
        Client::new(&ep, None).unwrap()
    }

    #[tokio::test]
    async fn retries_408_and_409_and_honors_retry_after_ms() {
        let (port, seen) = serve(vec![
            Resp {
                status: "408 Request Timeout",
                headers: "retry-after-ms: 10\r\n",
                body: Some(b"slow".to_vec()),
                close_early: false,
                declared_len: 0,
            },
            Resp {
                status: "409 Conflict",
                headers: "retry-after-ms: 10\r\n",
                body: Some(b"busy".to_vec()),
                close_early: false,
                declared_len: 0,
            },
            ok_sse("ok"),
        ])
        .await;
        let mut notes = VecNotes::default();
        let c = client_for(&format!("http://127.0.0.1:{port}")).stream_body(b"{}".to_vec(), None, &mut notes).await;
        assert_eq!(c.unwrap().message.content.as_deref(), Some("ok"));
        assert_eq!(retry_count(&notes), 2, "{:?}", notes.0);
        assert_eq!(seen.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn retries_once_when_stream_drops_before_any_output() {
        let (port, seen) = serve(vec![
            Resp {
                status: "200 OK",
                headers: "Content-Type: text/event-stream\r\n",
                body: None,
                close_early: true,
                declared_len: 500,
            },
            ok_sse("recovered"),
        ])
        .await;
        let mut notes = VecNotes::default();
        let c = client_for(&format!("http://127.0.0.1:{port}")).stream_body(b"{}".to_vec(), None, &mut notes).await;
        assert_eq!(c.unwrap().message.content.as_deref(), Some("recovered"));
        assert_eq!(seen.lock().unwrap().len(), 2);
        assert!(retry_count(&notes) >= 1, "{:?}", notes.0);
    }

    #[tokio::test]
    async fn does_not_retry_when_stream_drops_after_output_already_sent() {
        // Declare 500 bytes but send only a partial SSE chunk, then close:
        // the delta already reached the caller, so no retry may duplicate it.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port2 = listener.local_addr().unwrap().port();
        let seen2 = Arc::new(Mutex::new(Vec::new()));
        let seen_h = seen2.clone();
        tokio::spawn(async move {
            if let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                loop {
                    match sock.read(&mut tmp).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            buf.extend_from_slice(&tmp[..n]);
                            if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                                break;
                            }
                        }
                    }
                }
                seen_h.lock().unwrap().push("hit".to_string());
                let data = r#"data: {"choices":[{"delta":{"content":"partial"}}]}
"#
                .to_string()
                .into_bytes();
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 500\r\nConnection: close\r\n\r\n").await;
                let _ = sock.write_all(&data).await;
                let _ = sock.flush().await;
            }
            drop(listener);
        });
        let res = client_for(&format!("http://127.0.0.1:{port2}"))
            .stream_body(b"{}".to_vec(), None, &mut VecNotes::default())
            .await;
        assert!(res.is_err(), "expected mid-stream error, got {res:?}");
        assert_eq!(seen2.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn azure_query_string_preserved_on_chat_completions_request() {
        let (port, seen) = serve(vec![ok_sse("ok")]).await;
        let c = client_for(&format!("http://127.0.0.1:{port}/openai/deployments/gpt?api-version=2025-01-01"))
            .stream_body(b"{}".to_vec(), None, &mut VecNotes::default())
            .await;
        assert!(c.is_ok());
        assert_eq!(
            seen.lock().unwrap()[0],
            "POST /openai/deployments/gpt/chat/completions?api-version=2025-01-01 HTTP/1.1"
        );
    }
}
