//! Key routing for the peer join/question/sudo popup.

use super::Peers;
use super::panel::PopupKey;
use crossterm::event::KeyEvent;

impl Peers {
    /// Handle a key for the peer join/permission popup; true when consumed.
    pub(crate) fn popup_key(&mut self, k: KeyEvent) -> bool {
        match self.popup.key(&self.rows, k) {
            PopupKey::Consumed => true,
            PopupKey::Send(act) => {
                self.send(act);
                true
            }
            PopupKey::SendSecret { id, request, input } => {
                self.submit_secret(id, request, input);
                true
            }
            PopupKey::Inactive => false,
        }
    }
}
