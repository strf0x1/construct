//! The peer's `sudo` secret-prompt bridge (#519): turns the ACP turn's
//! `SecretPrompt` into one request on the peer link's `secret` channel and
//! resolves it when the hub's local human answers (or the link drops).
//!
//! The design choice: no password is ever logged, persisted or sent over ACP.
//! Pending prompts are keyed by a peer-local request id; dropping the asking
//! future sends a cancel so a stale dialog does not linger at the hub.

use construct_core::permission::{SecretPrompt, SecretReply, SudoAsk};
use construct_peer::secret::{Msg, Reply};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;

pub(super) struct Bridge {
    out: mpsc::UnboundedSender<Msg>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Reply>>>,
    next: AtomicU64,
    linked: AtomicBool,
}

impl Bridge {
    pub(super) fn new(out: mpsc::UnboundedSender<Msg>) -> Self {
        Self { out, pending: Mutex::new(HashMap::new()), next: AtomicU64::new(1), linked: AtomicBool::new(false) }
    }

    #[expect(clippy::unwrap_used, reason = "poisoned lock: the bridge cannot trust its pending map")]
    fn pending(&self) -> MutexGuard<'_, HashMap<u64, oneshot::Sender<Reply>>> {
        self.pending.lock().unwrap()
    }

    /// The link joined: prompts may go out when the hub advertises the
    /// `secret` channel; an older hub leaves them refused.
    pub(super) fn linked(&self, secret: bool) {
        self.linked.store(secret, Ordering::SeqCst);
    }

    /// The link ended: every waiting prompt is cancelled, never left hanging.
    pub(super) fn unlinked(&self) {
        self.linked.store(false, Ordering::SeqCst);
        let waiting: Vec<_> = self.pending().drain().collect();
        for (_, tx) in waiting {
            let _ = tx.send(Reply::Cancelled);
        }
    }

    /// Route one hub answer to the waiting prompt, if it is still open.
    pub(super) fn receive(&self, msg: Msg) {
        if let Msg::Answer { id, reply } = msg {
            let tx = self.pending().remove(&id);
            if let Some(tx) = tx {
                let _ = tx.send(reply);
            }
        }
    }
}

#[async_trait::async_trait]
impl SecretPrompt for Bridge {
    async fn ask_sudo(&self, ask: SudoAsk) -> SecretReply {
        if !self.available() {
            return SecretReply::Unsupported;
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending().insert(id, tx);
        let _forget = Forget { bridge: self, id };
        if self.out.send(Msg::Prompt { id, ask }).is_err() {
            return SecretReply::Unsupported;
        }
        match rx.await {
            Ok(Reply::Secret { password }) => SecretReply::Secret(Zeroizing::new(password)),
            Ok(Reply::Denied) => SecretReply::Denied,
            Ok(Reply::Cancelled) | Err(_) => SecretReply::Cancelled,
            Ok(Reply::Unsupported) => SecretReply::Unsupported,
        }
    }

    fn available(&self) -> bool {
        self.linked.load(Ordering::SeqCst) && !self.out.is_closed()
    }
}

/// Drop the pending entry when the asking future is cancelled; tell the hub
/// to dismiss its dialog if the prompt is still open.
struct Forget<'a> {
    bridge: &'a Bridge,
    id: u64,
}

impl Drop for Forget<'_> {
    fn drop(&mut self) {
        if self.bridge.pending().remove(&self.id).is_some() {
            let _ = self.bridge.out.send(Msg::Cancel { id: self.id });
        }
    }
}
