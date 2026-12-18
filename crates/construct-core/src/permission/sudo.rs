//! Transient `sudo` authentication prompts on `Perms` (#519, ADR 0091).
//!
//! The design choice: `Perms` only mediates the prompt channel, turn
//! cancellation, and password-free audit journaling. Passwords are never
//! cached, persisted, or recorded in `Event::Operation`.

use super::Perms;
use crate::event::Event;
use serde::{Deserialize, Serialize};
use std::future::Future;
use tokio::sync::watch;
use zeroize::Zeroizing;

/// A `sudo` invocation awaiting masked password authentication in the local TUI (#519).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SudoAsk {
    /// Exact raw arguments passed to `sudo` (excluding `argv[0]`).
    pub argv: Vec<String>,
    /// Resolved command and its arguments (after sudo flags).
    pub command: Vec<String>,
    /// Target user if `-u` / `--user` was specified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_user: Option<String>,
    /// Target group if `-g` / `--group` was specified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_group: Option<String>,
    /// Canonical working directory where `sudo` will run.
    pub cwd: String,
    /// 1-based attempt number (`1..=max_attempts`).
    pub attempt: u8,
    /// Maximum password attempts allowed before failing cleanly.
    pub max_attempts: u8,
    /// Optional retry notice shown on attempts > 1 (e.g. `"Incorrect password — try again"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
}

/// A pending peer-side `sudo` prompt: the peer's opaque request id and the
/// non-secret `SudoAsk` metadata (#519).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SudoPrompt {
    pub request: u64,
    pub ask: SudoAsk,
}

/// Reply to an interactive secret-input prompt (`Request::Sudo`).
///
/// Never implements `Serialize` and never prints its value in `Debug`; password
/// bytes are zeroized on drop via [`Zeroizing`].
pub enum SecretReply {
    /// Password entered by the user; zeroized on drop.
    Secret(Zeroizing<String>),
    /// User explicitly denied (e.g. pressed `Esc`).
    Denied,
    /// Active turn was cancelled (e.g. `Ctrl+C`).
    Cancelled,
    /// Front end does not support interactive secret prompts (headless, ACP, background).
    Unsupported,
}

impl std::fmt::Debug for SecretReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Secret(_) => f.write_str("Secret(<redacted>)"),
            Self::Denied => f.write_str("Denied"),
            Self::Cancelled => f.write_str("Cancelled"),
            Self::Unsupported => f.write_str("Unsupported"),
        }
    }
}

/// A non-ACP transport that can put a `sudo` secret prompt to the human
/// (peer links, #519). The ACP `session/request_permission` path never
/// carries passwords.
#[async_trait::async_trait]
pub trait SecretPrompt: Send + Sync {
    /// Ask for one `sudo` invocation; secrets never cross this trait's
    /// serialized forms or logs.
    async fn ask_sudo(&self, req: SudoAsk) -> SecretReply;
    /// True when the transport is currently able to reach the human.
    fn available(&self) -> bool;
}

async fn raced_secret(fut: impl Future<Output = SecretReply>, mut cancel: watch::Receiver<bool>) -> SecretReply {
    tokio::pin!(fut);
    loop {
        if *cancel.borrow() {
            return SecretReply::Cancelled;
        }
        tokio::select! {
            r = &mut fut => return r,
            res = cancel.changed() => if res.is_err() { return fut.await },
        }
    }
}

impl Perms {
    /// True when the active front end can show a masked `sudo` password dialog
    /// (local interactive TUI only; headless and ACP return `false`).
    pub fn supports_sudo(&self) -> bool {
        let ask = self.asker();
        ask.interactive() && ask.supports_secret()
    }

    /// Ask the local TUI user to authenticate one `sudo` invocation, racing
    /// against turn cancellation so `Ctrl+C` dismisses the dialog immediately.
    pub async fn ask_sudo(&self, req: SudoAsk, cancel: watch::Receiver<bool>) -> SecretReply {
        if *cancel.borrow() {
            return SecretReply::Cancelled;
        }
        let ask = self.asker();
        if !ask.interactive() || !ask.supports_secret() {
            return SecretReply::Unsupported;
        }
        raced_secret(ask.ask_secret(req), cancel).await
    }

    /// Record a password-free audit row in the session journal (`Event::Operation`).
    pub fn record_sudo(&self, scope: &str, detail: &str, decision: &str, reason: Option<String>) {
        self.record(Event::Operation {
            operation: "sudo".into(),
            scope: scope.into(),
            detail: detail.into(),
            decision: decision.into(),
            source: None,
            reason,
        });
    }
}
