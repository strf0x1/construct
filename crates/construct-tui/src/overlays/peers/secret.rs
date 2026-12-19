//! Moving one-shot peer `sudo` answers from the UI to the poller, off the
//! transcript-notice path, and routing pastes into the active peer popup.

use super::Peers;
use super::types::SecretAct;
use construct_core::permission::SecretReply;

impl Peers {
    /// Route a paste into the active peer popup. Only a `sudo` dialog takes
    /// text; every other peer popup swallows it so it cannot reach the composer.
    pub(crate) fn paste(&mut self, s: &str) -> bool {
        self.popup.paste(&self.rows, s)
    }

    pub(super) fn submit_secret(&self, id: String, request: u64, input: SecretReply) {
        if let Some(tx) = &self.secrets {
            let _ = tx.send(SecretAct { id, request, input });
        }
    }
}
