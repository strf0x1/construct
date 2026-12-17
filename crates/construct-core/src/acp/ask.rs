//! `construct acp` asking its client: a permission question goes out as
//! `session/request_permission`, and the option the client picks comes back
//! as the [`Decision`]. The server actor holds requests in flight. Each
//! session's `Perms` asks through a `ClientAsk` naming it.
//!
//! The design choice: every option id is a verdict (`once`, `session`,
//! `always`, `deny`, and `folder-session`/`folder-always` when a folder is on
//! offer), so an answer needs no table, and anything else (an unknown id, an
//! error, a client gone) denies. The request's `toolCallId` names the
//! question, not the tool call: `Perms` is not told which call is asking.

use super::rpc::RpcError;
use crate::permission::{Access, Ask, Decision, Request, SecretPrompt, SecretReply, SudoAsk, Verdict};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::{mpsc, oneshot};

pub(super) type Answer = Result<Value, RpcError>;
static NEXT_QUESTION: AtomicU64 = AtomicU64::new(1);

/// Messages a [`ClientAsk`] sends to its turn forwarder: open a permission
/// question or drop it if the waiting future is cancelled.
pub(super) enum AskMsg {
    Ask { key: u64, request: Request, answer: oneshot::Sender<Answer> },
    Forget(u64),
}

/// A stable internal question key survives replacement of its wire id.
struct Forget(mpsc::UnboundedSender<AskMsg>, u64);

impl Drop for Forget {
    fn drop(&mut self) {
        let _ = self.0.send(AskMsg::Forget(self.1));
    }
}

/// One turn's way of asking the server actor to question its client.
pub(super) struct ClientAsk {
    tx: mpsc::UnboundedSender<AskMsg>,
    /// A peer link's secret channel, when this turn may prompt for `sudo`.
    /// ACP permission requests carry no secret; interactive peer prompts only.
    secret: Option<Arc<dyn SecretPrompt>>,
}

impl ClientAsk {
    pub fn new(tx: mpsc::UnboundedSender<AskMsg>) -> Self {
        Self { tx, secret: None }
    }

    /// A turn that may also ask its client for a `sudo` password over the
    /// peer's separate secret channel. Wake turns keep `new` (no secret).
    pub fn with_secret(tx: mpsc::UnboundedSender<AskMsg>, secret: Option<Arc<dyn SecretPrompt>>) -> Self {
        Self { tx, secret }
    }
}

#[async_trait::async_trait]
impl Ask for ClientAsk {
    async fn ask(&self, request: Request) -> Decision {
        let key = NEXT_QUESTION.fetch_add(1, Ordering::Relaxed);
        let (answer, rx) = oneshot::channel();
        let _forget = Forget(self.tx.clone(), key);
        if self.tx.send(AskMsg::Ask { key, request, answer }).is_err() {
            return Decision::DENY;
        }
        match rx.await {
            Ok(Ok(result)) => decision(&result),
            _ => Decision::DENY,
        }
    }

    async fn ask_secret(&self, request: SudoAsk) -> SecretReply {
        match &self.secret {
            Some(secret) if secret.available() => secret.ask_sudo(request).await,
            _ => SecretReply::Unsupported,
        }
    }

    fn supports_secret(&self) -> bool {
        self.secret.as_ref().is_some_and(|secret| secret.available())
    }
}

/// `session/request_permission`'s params for question `id`.
pub fn params(session: &str, id: u64, req: &Request) -> Value {
    json!({
        "sessionId": session,
        "toolCall": {
            "toolCallId": format!("ask-{id}"),
            "title": title(req),
            "kind": kind(req),
            "status": "pending",
            "rawInput": serde_json::to_value(req).unwrap_or(Value::Null),
        },
        "options": options(req),
    })
}

fn title(req: &Request) -> String {
    match req {
        Request::Path(p) => {
            let rerun = if p.rerun { " (allowing runs the command again)" } else { "" };
            format!("{} access to {} for {}{rerun}", p.access.word(), p.paths.join(", "), p.tool)
        }
        Request::Operation(o) => format!("{} ({})", o.operation, o.scope),
        Request::Command(c) => format!("run flagged command ({}): {}", c.reason, c.command),
        Request::Sudo(s) => format!("sudo {}", s.argv.join(" ")),
    }
}

/// ACP's tool kind, so a client picks the right icon.
fn kind(req: &Request) -> &str {
    match req {
        Request::Path(p) if p.rerun => "execute",
        Request::Path(p) if p.access == Access::Write => "edit",
        Request::Path(_) => "read",
        Request::Operation(_) | Request::Command(_) | Request::Sudo(_) => "execute",
    }
}

/// The options offered, in `Request::offers`' order; a folder on offer adds
/// a folder-wide variant after each remembered answer.
pub fn options(req: &Request) -> Vec<Value> {
    let option = |id: &str, name: String, kind: &str| json!({ "optionId": id, "name": name, "kind": kind });
    let mut out = vec![];
    for v in req.offers() {
        match v {
            Verdict::Once => out.push(option("once", "Allow once".into(), "allow_once")),
            Verdict::Session => {
                out.push(option("session", "Allow for this session".into(), "allow_always"));
                if let Some(f) = req.folder() {
                    out.push(option("folder-session", format!("Allow {f} for this session"), "allow_always"));
                }
            }
            Verdict::Always => {
                out.push(option("always", "Always allow (saved to config.toml)".into(), "allow_always"));
                if let Some(f) = req.folder() {
                    out.push(option(
                        "folder-always",
                        format!("Always allow {f} (saved to config.toml)"),
                        "allow_always",
                    ));
                }
            }
            Verdict::Deny => out.push(option("deny", "Deny".into(), "reject_once")),
            Verdict::Cancel => {}
        }
    }
    out
}

/// The decision a `session/request_permission` result carries.
pub fn decision(result: &Value) -> Decision {
    let outcome = &result["outcome"];
    if outcome["outcome"] == "cancelled" {
        return Decision::CANCEL;
    }
    let (verdict, folder) = match outcome["optionId"].as_str() {
        Some("once") => (Verdict::Once, false),
        Some("session") => (Verdict::Session, false),
        Some("always") => (Verdict::Always, false),
        Some("folder-session") => (Verdict::Session, true),
        Some("folder-always") => (Verdict::Always, true),
        _ => return Decision::DENY,
    };
    Decision { verdict, folder }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permission::PathAsk;

    fn path(folder: Option<&str>) -> Request {
        Request::Path(PathAsk {
            tool: "read".into(),
            access: Access::Read,
            paths: vec!["/elsewhere/a.txt".into()],
            folder: folder.map(str::to_string),
            detail: String::new(),
            rerun: false,
            ahead: false,
            once_only: false,
        })
    }

    fn ids(req: &Request) -> Vec<String> {
        options(req).iter().map(|o| o["optionId"].as_str().unwrap().to_string()).collect()
    }

    #[test]
    fn the_options_are_what_the_tui_would_offer() {
        assert_eq!(ids(&path(None)), ["once", "session", "always", "deny"]);
        assert_eq!(
            ids(&path(Some("/elsewhere"))),
            ["once", "session", "folder-session", "always", "folder-always", "deny"]
        );
        // A write where the user's shell finds its commands: once or deny (#554).
        let Request::Path(mut once) = path(Some("/elsewhere")) else { unreachable!() };
        once.once_only = true;
        assert_eq!(ids(&Request::Path(once)), ["once", "deny"]);
        let p = params("s1", 4, &path(None));
        assert_eq!(p["toolCall"]["toolCallId"], "ask-4");
        assert_eq!(p["toolCall"]["title"], "read access to /elsewhere/a.txt for read");
        assert_eq!(p["toolCall"]["kind"], "read");
        assert_eq!(p["toolCall"]["rawInput"]["type"], "path");
    }

    #[test]
    fn an_answer_is_read_from_its_option_id_and_anything_else_denies() {
        let picked = |id: &str| decision(&json!({ "outcome": { "outcome": "selected", "optionId": id } }));
        assert_eq!(picked("once"), Decision { verdict: Verdict::Once, folder: false });
        assert_eq!(picked("folder-always"), Decision { verdict: Verdict::Always, folder: true });
        assert_eq!(picked("y"), Decision::DENY);
        assert_eq!(decision(&json!({ "outcome": { "outcome": "cancelled" } })), Decision::CANCEL);
        assert_eq!(decision(&json!({})), Decision::DENY);
    }

    #[tokio::test]
    async fn acp_client_ask_refuses_sudo_secret_prompts() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let client = ClientAsk::new(tx);
        assert!(!client.supports_secret());
        let reply = client
            .ask_secret(crate::permission::SudoAsk {
                argv: vec!["id".into()],
                command: vec!["id".into()],
                target_user: None,
                target_group: None,
                cwd: "/tmp".into(),
                attempt: 1,
                max_attempts: 3,
                notice: None,
            })
            .await;
        assert!(matches!(reply, crate::permission::SecretReply::Unsupported));
    }

    struct Secret;

    #[async_trait::async_trait]
    impl crate::permission::SecretPrompt for Secret {
        async fn ask_sudo(&self, _req: crate::permission::SudoAsk) -> crate::permission::SecretReply {
            crate::permission::SecretReply::Secret(zeroize::Zeroizing::new("pw42".into()))
        }

        fn available(&self) -> bool {
            true
        }
    }

    #[tokio::test]
    async fn acp_client_ask_supports_a_peer_secret_transport_when_available() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let client = ClientAsk::with_secret(tx, Some(std::sync::Arc::new(Secret)));
        assert!(client.supports_secret());
        let ask = crate::permission::SudoAsk {
            argv: vec!["id".into()],
            command: vec!["id".into()],
            target_user: None,
            target_group: None,
            cwd: "/tmp".into(),
            attempt: 1,
            max_attempts: 3,
            notice: None,
        };
        match client.ask_secret(ask).await {
            crate::permission::SecretReply::Secret(pw) => assert_eq!(pw.as_str(), "pw42"),
            other => panic!("expected secret, got {other:?}"),
        }
    }
}
