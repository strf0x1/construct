//! Whether a webhook request may wake anything: its auth, its content type,
//! and the event it becomes. Pure, so every refusal is unit-tested without a
//! socket.
//!
//! The design choice: a request is judged on what the route declares and
//! nothing the sender says about itself. A Bearer token or an HMAC-SHA256
//! signature of the exact body bytes, compared in constant time; a missing
//! credential is `401`, a wrong one `403`, and neither ever reaches a peer.

use construct_core::config::Webhook;
use hmac::{Hmac, Mac};
use serde_json::{Map, Value, json};
use sha2::Sha256;
use subtle::ConstantTimeEq;

/// Headers carried into the event: what kind of event it is and its
/// delivery id, never anything that authenticates it.
const KEPT_HEADERS: &[&str] = &[
    "content-type",
    "user-agent",
    "x-github-event",
    "x-github-delivery",
    "x-gitlab-event",
    "idempotency-key",
    "x-request-id",
];
/// Headers whose value names a delivery, so a resend is one wake.
const DELIVERY_HEADERS: &[&str] = &["x-github-delivery", "idempotency-key", "x-request-id"];

/// Why a request is turned away, as its HTTP status and words for the sender.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub(crate) status: u16,
    pub(crate) why: &'static str,
}

const fn refuse(status: u16, why: &'static str) -> Refusal {
    Refusal { status, why }
}

/// A route with its secret's value, resolved when the hub started.
pub(crate) struct Route {
    pub(crate) name: String,
    pub(crate) cfg: Webhook,
    pub(crate) secret: String,
}

impl Route {
    /// Check the credential in `header` (by lowercase name) against the body.
    pub(crate) fn authorize(&self, header: &dyn Fn(&str) -> Option<String>, body: &[u8]) -> Result<(), Refusal> {
        match self.cfg.auth.as_str() {
            "bearer" => {
                let Some(got) = header("authorization") else { return Err(refuse(401, "missing Authorization")) };
                let token = got.strip_prefix("Bearer ").unwrap_or_default();
                if token.as_bytes().ct_eq(self.secret.as_bytes()).into() {
                    Ok(())
                } else {
                    Err(refuse(403, "bad token"))
                }
            }
            _ => {
                let name = self.cfg.signature_header.to_ascii_lowercase();
                let Some(got) = header(&name) else { return Err(refuse(401, "missing signature")) };
                let hex = got.trim().strip_prefix("sha256=").unwrap_or(got.trim());
                let Some(sig) = unhex(hex) else { return Err(refuse(403, "bad signature")) };
                let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(self.secret.as_bytes()) else {
                    return Err(refuse(403, "bad signature"));
                };
                mac.update(body);
                mac.verify_slice(&sig).map_err(|_| refuse(403, "bad signature"))
            }
        }
    }
}

/// The body as event data: JSON for `application/json`, text for
/// `text/plain`; anything else is `415`.
pub(crate) fn body(content_type: Option<&str>, bytes: &[u8]) -> Result<Value, Refusal> {
    let mime = content_type.unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match mime.as_str() {
        "application/json" => serde_json::from_slice(bytes).map_err(|_| refuse(400, "body is not JSON")),
        "text/plain" => Ok(Value::String(String::from_utf8_lossy(bytes).into_owned())),
        _ => Err(refuse(415, "send application/json or text/plain")),
    }
}

/// The relayed event's summary, data and delivery id.
pub(crate) fn event(
    route: &str,
    header: &dyn Fn(&str) -> Option<String>,
    body: Value,
) -> (String, Value, Option<String>) {
    let mut headers = Map::new();
    for h in KEPT_HEADERS {
        if let Some(v) = header(h) {
            headers.insert((*h).to_string(), Value::String(construct_core::text::truncate(&v, 200)));
        }
    }
    let kind = header("x-github-event").or_else(|| header("x-gitlab-event"));
    let summary = match kind {
        Some(k) => format!("webhook {route} ({})", construct_core::text::truncate(&k, 60)),
        None => format!("webhook {route}"),
    };
    let dedup = DELIVERY_HEADERS.iter().find_map(|h| header(h)).map(|v| construct_core::text::truncate(&v, 200));
    (summary, json!({ "route": route, "headers": headers, "body": body }), dedup)
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| s.get(i..i + 2).and_then(|b| u8::from_str_radix(b, 16).ok())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(auth: &str) -> Route {
        let cfg = Webhook {
            peer: "pi".into(),
            wake: "ci".into(),
            auth: auth.into(),
            secret: "CI".into(),
            ..Webhook::default()
        };
        Route { name: "ci".into(), cfg, secret: "s3cret".into() }
    }

    fn sign(body: &[u8]) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(b"s3cret").unwrap();
        mac.update(body);
        let bytes = mac.finalize().into_bytes();
        format!("sha256={}", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>())
    }

    #[test]
    fn an_hmac_route_takes_only_a_signature_of_the_exact_body() {
        let r = route("hmac-sha256");
        let body = b"{\"ref\":\"main\"}";
        let good = sign(body);
        let with = |v: Option<String>| move |h: &str| (h == "x-hub-signature-256").then(|| v.clone()).flatten();
        assert_eq!(r.authorize(&with(Some(good.clone())), body), Ok(()));
        assert_eq!(r.authorize(&with(Some(good.trim_start_matches("sha256=").into())), body), Ok(()), "bare hex");
        assert_eq!(r.authorize(&with(None), body).unwrap_err().status, 401);
        assert_eq!(r.authorize(&with(Some(good)), b"{\"ref\":\"evil\"}").unwrap_err().status, 403, "body changed");
        assert_eq!(r.authorize(&with(Some("sha256=zz".into())), body).unwrap_err().status, 403);
    }

    #[test]
    fn a_bearer_route_takes_only_its_token() {
        let r = route("bearer");
        let with = |v: &'static str| move |h: &str| (h == "authorization").then(|| v.to_string());
        assert_eq!(r.authorize(&with("Bearer s3cret"), b""), Ok(()));
        assert_eq!(r.authorize(&with("Bearer s3cre"), b"").unwrap_err().status, 403);
        assert_eq!(r.authorize(&with("s3cret"), b"").unwrap_err().status, 403, "no scheme");
        assert_eq!(r.authorize(&|_: &str| None, b"").unwrap_err().status, 401);
    }

    #[test]
    fn the_body_is_json_or_text_and_the_event_keeps_only_harmless_headers() {
        assert_eq!(body(Some("application/json; charset=utf-8"), b"{\"a\":1}").unwrap(), json!({ "a": 1 }));
        assert_eq!(body(Some("text/plain"), b"hi").unwrap(), json!("hi"));
        assert_eq!(body(Some("application/json"), b"nope").unwrap_err().status, 400);
        assert_eq!(body(Some("application/xml"), b"<a/>").unwrap_err().status, 415);
        assert_eq!(body(None, b"").unwrap_err().status, 415);
        let h = |n: &str| match n {
            "x-github-event" => Some("push".to_string()),
            "x-github-delivery" => Some("d-1".to_string()),
            "authorization" => Some("Bearer s3cret".to_string()),
            _ => None,
        };
        let (summary, data, dedup) = event("ci", &h, json!({}));
        assert_eq!((summary.as_str(), dedup.as_deref()), ("webhook ci (push)", Some("d-1")));
        assert!(data["headers"].get("authorization").is_none(), "{data}");
        assert_eq!(data["route"], "ci");
    }
}
