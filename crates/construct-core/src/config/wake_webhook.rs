//! `[wake.webhooks.<name>]` routes for the optional loopback webhook listener
//! in standalone `construct watch` (#420, #548). Pure data and validation;
//! the listener lives above core (`construct-webhook`) so lean and bare
//! builds never link an HTTP server.

use super::hub::WEBHOOK_BODY_MAX;
use super::wake::{WakeRuntimeConfig, WakeTriggerConfig};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::net::SocketAddr;

/// One local webhook route: who may call it, and which `[[wakes]]` trigger
/// its verified event wakes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WakeWebhook {
    /// The `[[wakes]]` trigger (`kind = "webhook"`) the event feeds.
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
}

impl Default for WakeWebhook {
    fn default() -> Self {
        Self {
            wake: String::new(),
            auth: "hmac-sha256".into(),
            secret: String::new(),
            signature_header: "x-hub-signature-256".into(),
            max_body: 64 << 10,
            rate: 60,
        }
    }
}

impl WakeWebhook {
    /// Why this route cannot be used, if it cannot.
    pub(super) fn check(&self, name: &str) -> Result<(), String> {
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return Err("a route name is letters, digits, `-` and `_`".into());
        }
        for (key, v) in [("wake", &self.wake), ("secret", &self.secret)] {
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
        Ok(())
    }
}

/// `[wake] webhooks_listen` and `[wake.webhooks.<name>]`: a loopback address
/// when routes exist, each route naming an existing `kind = "webhook"` trigger.
pub(super) fn validate(runtime: &WakeRuntimeConfig, triggers: &[WakeTriggerConfig]) -> Result<(), String> {
    if let Some(raw) = runtime.webhooks_listen.as_deref() {
        let addr: SocketAddr = raw.parse().map_err(|e| format!("wake.webhooks_listen: {e}"))?;
        if !addr.ip().is_loopback() {
            return Err(format!("wake.webhooks_listen must be a loopback address like 127.0.0.1:9444, not {raw:?}"));
        }
    }
    if !runtime.webhooks.is_empty() && runtime.webhooks_listen.is_none() {
        return Err("wake.webhooks needs wake.webhooks_listen, the loopback address to accept them on".into());
    }
    let hooks: BTreeSet<&str> = triggers.iter().filter(|t| t.kind == "webhook").map(|t| t.name.as_str()).collect();
    for (name, w) in &runtime.webhooks {
        w.check(name).map_err(|e| format!("wake.webhooks.{name}: {e}"))?;
        if !hooks.contains(w.wake.as_str()) {
            return Err(format!(
                "wake.webhooks.{name}: wake {:?} is not a `[[wakes]]` trigger of kind \"webhook\"",
                w.wake
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_local_webhook_routes_against_loopback_and_webhook_triggers() {
        let hook = WakeTriggerConfig { name: "ci".into(), kind: "webhook".into(), ..Default::default() };
        let timer = WakeTriggerConfig {
            name: "tick".into(),
            kind: "timer".into(),
            every: Some("1m".into()),
            ..Default::default()
        };
        let mut rt: WakeRuntimeConfig =
            toml::from_str("webhooks_listen = \"127.0.0.1:9444\"\n[webhooks.ci]\nwake = \"ci\"\nsecret = \"CI\"\n")
                .unwrap();
        assert!(
            validate(&rt, &[hook.clone(), timer.clone()]).is_ok(),
            "{:?}",
            validate(&rt, std::slice::from_ref(&hook))
        );
        let no_listen = WakeRuntimeConfig { webhooks_listen: None, ..rt.clone() };
        assert!(validate(&no_listen, std::slice::from_ref(&hook)).unwrap_err().contains("webhooks_listen"));
        rt.webhooks_listen = Some("0.0.0.0:9444".into());
        assert!(validate(&rt, std::slice::from_ref(&hook)).unwrap_err().contains("loopback"));
        rt.webhooks_listen = Some("127.0.0.1:9444".into());
        assert!(validate(&rt, std::slice::from_ref(&timer)).unwrap_err().contains("kind \"webhook\""));
        rt.webhooks.get_mut("ci").unwrap().auth = "basic".into();
        assert!(validate(&rt, &[hook]).unwrap_err().starts_with("wake.webhooks.ci: auth"));
        assert!(validate(&WakeRuntimeConfig::default(), &[timer]).is_ok());
    }

    #[test]
    fn a_route_needs_a_wake_a_secret_name_and_valid_auth_and_bounds() {
        let ok: WakeWebhook = toml::from_str("wake = \"ci\"\nsecret = \"CI_HOOK\"\n").unwrap();
        assert_eq!((ok.auth.as_str(), ok.rate, ok.max_body), ("hmac-sha256", 60, 64 << 10));
        assert!(ok.check("ci").is_ok());
        assert!(ok.check("ci/../x").unwrap_err().contains("route name"));
        let mut bad = ok.clone();
        bad.wake.clear();
        assert!(bad.check("ci").unwrap_err().contains("`wake` is required"));
        let mut bad = ok.clone();
        bad.secret.clear();
        assert!(bad.check("ci").unwrap_err().contains("`secret` is required"));
        let mut bad = ok.clone();
        bad.auth = "basic".into();
        assert!(bad.check("ci").unwrap_err().contains("auth"));
        let mut bad = ok.clone();
        bad.max_body = WEBHOOK_BODY_MAX + 1;
        assert!(bad.check("ci").is_err());
        let mut bad = ok;
        bad.rate = 0;
        assert!(bad.check("ci").unwrap_err().contains("rate"));
    }
}
