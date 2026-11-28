//! The hub's webhook listener (#420): `POST /hooks/<route>` from GitHub, CI
//! or an alerting system, verified here and relayed to the route's peer on
//! the `wake` channel, so a dropped peer never opens a port of its own.
//!
//! The design choice: everything that decides whether a request may wake
//! anything happens here, before a peer is touched. In order: the route
//! exists, the method is `POST`, the body fits `max_body` (read under that
//! limit and a deadline), the credential is right (`verify.rs`), the body is
//! JSON or text, and the route is under its `rate`. Only then does the hub
//! look at the peer: sent on its live link, held for it (`offline =
//! "queue"`), or `503`. The listener is opened only when `[hub]
//! webhooks_listen` is set, on exactly that address.

mod verify;

use crate::state::{Hub, Relay, lock, now, stopped};
use anyhow::{Context, Result};
use construct_core::budget::Meter;
use construct_core::config::{Budget, HubConfig};
use construct_peer::wake::Relayed;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::json;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, watch};
use verify::{Refusal, Route};

/// Connections served at once; more wait for a slot.
const CONNS: usize = 32;
/// How long a client may take to send its headers, and its body.
const HEADERS_WITHIN: Duration = Duration::from_secs(10);
const BODY_WITHIN: Duration = Duration::from_secs(10);

/// One route and its rate meter.
struct Live {
    route: Route,
    rate: Budget,
    meter: Mutex<Meter>,
}

/// The routes, with their secrets resolved.
pub(crate) struct Routes(HashMap<String, Live>);

impl Routes {
    /// Resolve every route's secret; a name that does not resolve stops the
    /// hub from starting rather than accepting webhooks it cannot verify.
    pub(crate) fn resolve(cfg: &HubConfig) -> Result<Self> {
        let mut out = HashMap::new();
        for (name, w) in &cfg.webhooks {
            let secret = construct_core::secrets::get(&w.secret).with_context(|| {
                format!(
                    "hub.webhooks.{name}: the secret {:?} does not resolve; set it in the hub's environment or with `construct secrets set {}`",
                    w.secret, w.secret
                )
            })?;
            let rate = Budget { window: "1m".into(), requests: Some(w.rate), tokens: None, usd: None };
            let route = Route { name: name.clone(), cfg: w.clone(), secret };
            out.insert(name.clone(), Live { route, rate, meter: Mutex::new(Meter::default()) });
        }
        Ok(Self(out))
    }
}

/// Bind the webhook address, before the hub reports itself ready.
pub(crate) async fn bind(addr: &str) -> Result<TcpListener> {
    TcpListener::bind(addr).await.with_context(|| format!("hub.webhooks_listen: listen on {addr}"))
}

/// Serve webhooks on `tcp` until the hub stops.
pub(crate) async fn serve(tcp: TcpListener, hub: Hub, routes: Routes, mut stop: watch::Receiver<bool>) {
    let routes = Arc::new(routes);
    let slots = Arc::new(Semaphore::new(CONNS));
    loop {
        let (stream, addr) = tokio::select! {
            a = tcp.accept() => match a { Ok(a) => a, Err(_) => continue },
            () = stopped(&mut stop) => return,
        };
        let Ok(slot) = slots.clone().acquire_owned().await else { return };
        let (hub, routes) = (hub.clone(), routes.clone());
        tokio::spawn(async move {
            let service = hyper::service::service_fn(move |req| {
                let (hub, routes) = (hub.clone(), routes.clone());
                async move { Ok::<_, std::convert::Infallible>(handle(req, &hub, &routes, addr).await) }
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

async fn handle(req: Request<Incoming>, hub: &Hub, routes: &Routes, from: SocketAddr) -> Response<Full<Bytes>> {
    let path = req.uri().path().to_string();
    let Some(live) = path.strip_prefix("/hooks/").and_then(|n| routes.0.get(n)) else {
        return reply(404, json!({ "error": "no such webhook" }), None);
    };
    match accept(req, hub, live).await {
        Ok((status, body)) => reply(status, body, None),
        Err((r, retry)) => {
            eprintln!("construct hub: webhook {} from {from} refused: {}", live.route.name, r.why);
            reply(r.status, json!({ "error": r.why }), retry)
        }
    }
}

type Refused = (Refusal, Option<u64>);

async fn accept(req: Request<Incoming>, hub: &Hub, live: &Live) -> Result<(u16, serde_json::Value), Refused> {
    let no = |status, why| (Refusal { status, why }, None);
    if req.method() != hyper::Method::POST {
        return Err(no(405, "POST only"));
    }
    let (parts, body) = req.into_parts();
    let header = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
    let max = live.route.cfg.max_body;
    if header("content-length").and_then(|n| n.parse::<usize>().ok()).is_some_and(|n| n > max) {
        return Err(no(413, "body too large"));
    }
    let bytes = match tokio::time::timeout(BODY_WITHIN, Limited::new(body, max).collect()).await {
        Ok(Ok(b)) => b.to_bytes(),
        Ok(Err(_)) => return Err(no(413, "body too large")),
        Err(_) => return Err(no(408, "body too slow")),
    };
    live.route.authorize(&header, &bytes).map_err(|r| (r, None))?;
    let value = verify::body(header("content-type").as_deref(), &bytes).map_err(|r| (r, None))?;
    let admitted = live.meter.lock().unwrap_or_else(std::sync::PoisonError::into_inner).admit(&live.rate, now());
    if let Err(spent) = admitted {
        return Err((Refusal { status: 429, why: "too many requests for this webhook" }, Some(spent.reset_in)));
    }
    let (summary, data, dedup_key) = verify::event(&live.route.name, &header, value);
    let cfg = &live.route.cfg;
    let id = next_id();
    let w = Relayed { id: id.clone(), trigger: cfg.wake.clone(), summary, data, dedup_key };
    let hold = (cfg.offline == "queue").then(|| {
        let ttl = construct_core::config::parse_duration(&cfg.queue_ttl).map_or(900, |d| d.as_secs());
        now().saturating_add(ttl)
    });
    match lock(hub).relay(&cfg.peer, w, hold) {
        Relay::Sent => Ok((202, json!({ "id": id, "peer": cfg.peer }))),
        Relay::Held => Ok((202, json!({ "id": id, "peer": cfg.peer, "held": true }))),
        Relay::Offline => Err(no(503, "the peer is offline")),
        Relay::Full => Err(no(503, "the peer is offline and its held webhooks are full")),
    }
}

fn reply(status: u16, body: serde_json::Value, retry_after: Option<u64>) -> Response<Full<Bytes>> {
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

/// A webhook id (`h-<epoch_ms>-<seq>`), which the peer uses as the wake id.
fn next_id() -> String {
    format!("h-{}-{}", construct_core::wake::now_ms(), NEXT.fetch_add(1, Ordering::Relaxed))
}
