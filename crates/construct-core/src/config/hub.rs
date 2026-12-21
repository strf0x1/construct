//! `[hub]`: what a running `construct hub` applies to its peers. Each peer's
//! model budget (#418) and the webhooks it accepts and relays to them
//! (#420). Plain data kept in `config`; the hub does the work.
//!
//! The design choice: a webhook route names its secret, never holds it. The
//! value is looked up (env, then keyring) when the hub starts, so
//! `config.toml` and `construct config` never show it, and a route whose
//! secret does not resolve stops the hub from starting rather than
//! accepting webhooks nobody can verify.

use super::Budget;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The largest `max_body` a route may set.
pub const WEBHOOK_BODY_MAX: usize = 1 << 20;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HubConfig {
    /// Every peer's ceiling, unless it has its own.
    pub budget: Budget,
    /// One peer's ceiling by id, in place of `budget`.
    pub budgets: BTreeMap<String, Budget>,
    /// Where to accept webhooks (`host:port`). Unset, the hub opens no HTTP
    /// port at all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub webhooks_listen: Option<String>,
    /// Routes by name: `POST /hooks/<name>`.
    pub webhooks: BTreeMap<String, Webhook>,
}

/// One webhook route: who may call it, and which peer's wake it becomes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Webhook {
    /// The peer it is relayed to.
    pub peer: String,
    /// That peer's `[[wakes]]` trigger (`kind = "webhook"`).
    pub wake: String,
    /// `"hmac-sha256"` (a signature of the body, as GitHub sends) or
    /// `"bearer"` (`Authorization: Bearer <secret>`).
    pub auth: String,
    /// The name of the secret (an env var or keyring entry), not its value.
    pub secret: String,
    /// The header an HMAC signature comes in (`sha256=<hex>`, or bare hex).
    pub signature_header: String,
    /// The largest body accepted, in bytes.
    pub max_body: usize,
    /// Requests accepted per minute; more are answered `429`.
    pub rate: u64,
    /// With the peer offline: `"reject"` answers `503`, `"queue"` holds the
    /// webhook (at most 32 per peer) until the peer is back or `queue_ttl` ends.
    pub offline: String,
    /// How long a queued webhook is kept while its peer is offline.
    pub queue_ttl: String,
}

impl Default for Webhook {
    fn default() -> Self {
        Self {
            peer: String::new(),
            wake: String::new(),
            auth: "hmac-sha256".into(),
            secret: String::new(),
            signature_header: "x-hub-signature-256".into(),
            max_body: 64 << 10,
            rate: 60,
            offline: "reject".into(),
            queue_ttl: "15m".into(),
        }
    }
}

impl HubConfig {
    #[must_use]
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    /// The ceiling for `peer`.
    #[must_use]
    pub fn budget_for(&self, peer: &str) -> &Budget {
        self.budgets.get(peer).unwrap_or(&self.budget)
    }

    /// Why a table cannot be used, if one cannot.
    pub fn check(&self) -> Result<(), String> {
        self.budget.check("hub.budget")?;
        self.budgets.iter().try_for_each(|(id, b)| b.check(&format!("hub.budgets.{id}")))?;
        if !self.webhooks.is_empty() && self.webhooks_listen.is_none() {
            return Err("hub.webhooks needs hub.webhooks_listen, the address to accept them on".into());
        }
        self.webhooks.iter().try_for_each(|(name, w)| w.check(name).map_err(|e| format!("hub.webhooks.{name}: {e}")))
    }
}

impl Webhook {
    fn check(&self, name: &str) -> Result<(), String> {
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Err("a route name is letters, digits, `-` and `_`".into());
        }
        for (key, v) in [("peer", &self.peer), ("wake", &self.wake), ("secret", &self.secret)] {
            if v.trim().is_empty() {
                return Err(format!("`{key}` is required"));
            }
        }
        if !matches!(self.auth.as_str(), "hmac-sha256" | "bearer") {
            return Err(format!("auth must be \"hmac-sha256\" or \"bearer\", not {:?}", self.auth));
        }
        if self.max_body == 0 || self.max_body > WEBHOOK_BODY_MAX {
            return Err(format!("max_body must be between 1 and {WEBHOOK_BODY_MAX}"));
        }
        if self.rate == 0 {
            return Err("rate must be at least 1 a minute".into());
        }
        if !matches!(self.offline.as_str(), "reject" | "queue") {
            return Err(format!("offline must be \"reject\" or \"queue\", not {:?}", self.offline));
        }
        super::parse_duration(&self.queue_ttl).map(|_| ()).map_err(|e| format!("queue_ttl: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_peers_own_table_replaces_the_default_whole() {
        let hub: HubConfig =
            toml::from_str("[budget]\nrequests = 100\ntokens = 50000\n[budgets.pi]\nwindow = \"10m\"\nrequests = 5\n")
                .unwrap();
        assert_eq!(hub.budget_for("other").requests, Some(100));
        let pi = hub.budget_for("pi");
        assert_eq!((pi.requests, pi.tokens, pi.window_secs()), (Some(5), None, 600));
        assert!(hub.check().is_ok());
        assert!(Budget::default().is_unset() && HubConfig::default().is_default());
    }

    #[test]
    fn a_webhook_route_needs_a_listener_a_peer_a_wake_and_a_secret_name() {
        let ok: HubConfig = toml::from_str(
            "webhooks_listen = \"127.0.0.1:9444\"\n[webhooks.ci]\npeer = \"pi\"\nwake = \"ci\"\nsecret = \"CI_HOOK\"\n",
        )
        .unwrap();
        assert!(ok.check().is_ok(), "{:?}", ok.check());
        let ci = &ok.webhooks["ci"];
        assert_eq!((ci.auth.as_str(), ci.rate, ci.offline.as_str()), ("hmac-sha256", 60, "reject"));
        let no_listen = HubConfig { webhooks_listen: None, ..ok.clone() };
        assert!(no_listen.check().unwrap_err().contains("webhooks_listen"));
        let mut bad = ok.clone();
        bad.webhooks.get_mut("ci").unwrap().auth = "basic".into();
        assert!(bad.check().unwrap_err().starts_with("hub.webhooks.ci: auth"));
        let mut big = ok.clone();
        big.webhooks.get_mut("ci").unwrap().max_body = WEBHOOK_BODY_MAX + 1;
        assert!(big.check().is_err());
        let mut odd = ok;
        let w = odd.webhooks.remove("ci").unwrap();
        odd.webhooks.insert("ci/../x".into(), w);
        assert!(odd.check().unwrap_err().contains("route name"));
    }
}
