//! Transient `sudo` authentication prompts on `Perms` (#519, ADR 0091).
//!
//! The design choice: `Perms` only mediates the prompt channel, turn
//! cancellation, and password-free audit journaling. Passwords are never
//! cached, persisted, or recorded in `Event::Operation`.

use super::{Perms, SecretReply, SudoAsk};
use crate::event::Event;
use std::future::Future;
use tokio::sync::watch;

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
