//! HTTP/1 server for verified webhook routes (#420, #548). Everything that
//! decides whether a request may wake anything happens before the handler:
//! route, method, body under `max_body` and a deadline, credential, content
//! type, and the route's per-minute rate. The handler is synchronous because
//! both callers (the hub relay under its lock, the watch channel) are.

use crate::route::Route;
use crate::verify::{self, Refusal};
use construct_core::budget::Meter;
use construct_core::config::Budget;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, watch};

/// Connections served at once; more wait for a slot.
const CONNS: usize = 32;
/// How long a client may take to send its headers, and its body.
const HEADERS_WITHIN: Duration = Duration::from_secs(10);
const BODY_WITHIN: Duration = Duration::from_secs(10);

/// One verified request, handed to a route handler.
pub struct Event {
    pub id: String,
    pub route: String,
    pub summary: String,
    pub data: Value,
    pub dedup_key: Option<String>,
    pub from: SocketAddr,
}

/// What a handler decided after an event passed verification.
pub enum Outcome {
    /// Deliver it; `202` with this JSON body.
    Accepted(Value),
    /// Leave it undelivered with this status, error JSON and optional
    /// `retry-after`.
    Refused { status: u16, why: String, retry_after: Option<u64> },
}

/// One route and its rate meter.
struct Live {
    route: Route,
    rate: Budget,
    meter: Mutex<Meter>,
}

/// Bind a webhook address.
pub async fn bind(addr: &str) -> std::io::Result<TcpListener> {
    TcpListener::bind(addr).await
}

/// Serve webhooks on `tcp` until `stop` turns `true`. A handler refusal or
/// admission refusal is logged without the request's secret.
pub async fn serve(
    tcp: TcpListener,
    routes: Vec<Route>,
    handler: Arc<dyn Fn(&Event) -> Outcome + Send + Sync>,
    mut stop: watch::Receiver<bool>,
) {
    let mut map = HashMap::with_capacity(routes.len());
    for route in routes {
        let rate = Budget { window: "1m".into(), requests: Some(route.rate), tokens: None, usd: None };
        map.insert(route.name.clone(), Live { route, rate, meter: Mutex::new(Meter::default()) });
    }
    let routes = Arc::new(map);
    let slots = Arc::new(Semaphore::new(CONNS));
    loop {
        let (stream, addr) = tokio::select! {
            a = tcp.accept() => match a { Ok(a) => a, Err(_) => continue },
            () = stopped(&mut stop) => return,
        };
        let Ok(slot) = slots.clone().acquire_owned().await else { return };
        let (routes, handler) = (routes.clone(), handler.clone());
        tokio::spawn(async move {
            let service = hyper::service::service_fn(move |req| {
                let (routes, handler) = (routes.clone(), handler.clone());
                async move { Ok::<_, std::convert::Infallible>(handle(req, &routes, &handler, addr).await) }
            });
            let conn = hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(HEADERS_WITHIN)
                .keep_alive(false)
                .serve_connection(TokioIo::new(stream), service);
            let _ = conn.await;
            drop(slot);
        });
    }
}

async fn stopped(rx: &mut watch::Receiver<bool>) {
    let _ = rx.wait_for(|&s| s).await;
}

async fn handle(
    req: Request<Incoming>,
    routes: &HashMap<String, Live>,
    handler: &Arc<dyn Fn(&Event) -> Outcome + Send + Sync>,
    from: SocketAddr,
) -> Response<Full<Bytes>> {
    let path = req.uri().path().to_string();
    let Some(live) = path.strip_prefix("/hooks/").and_then(|n| routes.get(n)) else {
        return reply(404, json!({ "error": "no such webhook" }), None);
    };
    match accept(req, live, handler, from).await {
        Ok((status, body)) => reply(status, body, None),
        Err((r, retry)) => {
            eprintln!("construct: webhook {} from {from} refused: {}", live.route.name, r.why);
            reply(r.status, json!({ "error": r.why }), retry)
        }
    }
}

type Refused = (Refusal, Option<u64>);

async fn accept(
    req: Request<Incoming>,
    live: &Live,
    handler: &Arc<dyn Fn(&Event) -> Outcome + Send + Sync>,
    from: SocketAddr,
) -> Result<(u16, Value), Refused> {
    let no = |status, why: &str| (Refusal { status, why: why.into() }, None);
    if req.method() != hyper::Method::POST {
        return Err(no(405, "POST only"));
    }
    let (parts, body) = req.into_parts();
    let header = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
    let max = live.route.max_body;
    if header("content-length").and_then(|n| n.parse::<usize>().ok()).is_some_and(|n| n > max) {
        return Err(no(413, "body too large"));
    }
    let bytes = match tokio::time::timeout(BODY_WITHIN, Limited::new(body, max).collect()).await {
        Ok(Ok(b)) => b.to_bytes(),
        Ok(Err(_)) => return Err(no(413, "body too large")),
        Err(_) => return Err(no(408, "body too slow")),
    };
    verify::authorize(&live.route, &header, &bytes).map_err(|r| (r, None))?;
    let value = verify::body(header("content-type").as_deref(), &bytes).map_err(|r| (r, None))?;
    let now = construct_core::wake::now_ms() / 1000;
    let admitted = live.meter.lock().unwrap_or_else(std::sync::PoisonError::into_inner).admit(&live.rate, now);
    if let Err(spent) = admitted {
        return Err((Refusal { status: 429, why: "too many requests for this webhook".into() }, Some(spent.reset_in)));
    }
    let (summary, data, dedup_key) = verify::event(&live.route.name, &header, value);
    let event = Event { id: next_id(), route: live.route.name.clone(), summary, data, dedup_key, from };
    match handler(&event) {
        Outcome::Accepted(body) => Ok((202, body)),
        Outcome::Refused { status, why, retry_after } => Err((Refusal { status, why }, retry_after)),
    }
}

fn reply(status: u16, body: Value, retry_after: Option<u64>) -> Response<Full<Bytes>> {
    let mut r = Response::new(Full::new(Bytes::from(body.to_string())));
    *r.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let h = r.headers_mut();
    h.insert(hyper::header::CONTENT_TYPE, hyper::header::HeaderValue::from_static("application/json"));
    if let Some(s) = retry_after
        && let Ok(v) = hyper::header::HeaderValue::from_str(&s.to_string())
    {
        h.insert(hyper::header::RETRY_AFTER, v);
    }
    r
}

static NEXT: AtomicU64 = AtomicU64::new(1);

/// A webhook id (`h-<epoch_ms>-<seq>`).
fn next_id() -> String {
    format!("h-{}-{}", construct_core::wake::now_ms(), NEXT.fetch_add(1, Ordering::Relaxed))
}
