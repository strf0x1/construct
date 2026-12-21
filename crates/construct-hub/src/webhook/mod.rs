//! The hub's webhook routes (#420): resolve each `[hub.webhooks.<name>]`
//! route's secret before the hub reports ready, then hand every verified
//! event to the hub relay on the `wake` channel (#548).
//!
//! The design choice: authentication, body limits, content type and rate
//! belong to `construct-webhook` (shared with standalone `construct watch`);
//! this module only maps a verified route to its peer and offline policy.

use crate::state::{self, Hub, Relay};
use anyhow::{Context, Result};
use construct_core::config::{HubConfig, Webhook};
use construct_peer::wake::Relayed;
use construct_webhook::{Event, Outcome, Route};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// The routes with their secrets resolved, ready to serve.
pub(crate) struct Webhooks {
    cfg: BTreeMap<String, Webhook>,
    routes: Vec<Route>,
}

impl Webhooks {
    /// Resolve every route's secret; a name that does not resolve stops the
    /// hub from starting rather than accepting webhooks it cannot verify.
    pub(crate) fn resolve(cfg: &HubConfig) -> Result<Self> {
        let mut routes = Vec::new();
        for (name, w) in &cfg.webhooks {
            let secret = construct_core::secrets::get(&w.secret).with_context(|| {
                format!(
                    "hub.webhooks.{name}: the secret {:?} does not resolve; set it in the hub's environment or with `construct secrets set {}`",
                    w.secret, w.secret
                )
            })?;
            routes.push(Route {
                name: name.clone(),
                auth: w.auth.clone(),
                secret,
                signature_header: w.signature_header.clone(),
                max_body: w.max_body,
                rate: w.rate,
            });
        }
        Ok(Self { cfg: cfg.webhooks.clone(), routes })
    }

    /// Serve the routes until `stop` turns `true`.
    pub(crate) fn serve(self, tcp: TcpListener, hub: Hub, stop: watch::Receiver<bool>) -> JoinHandle<()> {
        let cfg = Arc::new(self.cfg);
        let handler: Arc<dyn Fn(&Event) -> Outcome + Send + Sync> = Arc::new(move |ev| {
            let Some(route) = cfg.get(&ev.route) else {
                return Outcome::Refused { status: 500, why: "no such webhook route".into(), retry_after: None };
            };
            let w = Relayed {
                id: ev.id.clone(),
                trigger: route.wake.clone(),
                summary: ev.summary.clone(),
                data: ev.data.clone(),
                dedup_key: ev.dedup_key.clone(),
            };
            let hold = (route.offline == "queue").then(|| {
                let ttl = construct_core::config::parse_duration(&route.queue_ttl).map_or(900, |d| d.as_secs());
                state::now().saturating_add(ttl)
            });
            match state::lock(&hub).relay(&route.peer, w, hold) {
                Relay::Sent => Outcome::Accepted(json!({ "id": ev.id, "peer": route.peer })),
                Relay::Held => Outcome::Accepted(json!({ "id": ev.id, "peer": route.peer, "held": true })),
                Relay::Offline => {
                    Outcome::Refused { status: 503, why: "the peer is offline".into(), retry_after: None }
                }
                Relay::Full => Outcome::Refused {
                    status: 503,
                    why: "the peer is offline and its held webhooks are full".into(),
                    retry_after: None,
                },
            }
        });
        let routes = self.routes;
        tokio::spawn(construct_webhook::serve(tcp, routes, handler, stop))
    }
}

/// Bind the webhook address, before the hub reports itself ready.
pub(crate) async fn bind(addr: &str) -> Result<TcpListener> {
    construct_webhook::bind(addr).await.with_context(|| format!("hub.webhooks_listen: listen on {addr}"))
}
