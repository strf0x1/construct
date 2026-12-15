//! Peer activity and disconnect accounting (#529).

use super::{Peer, Registry};

impl Registry {
    /// Record confirmed authenticated activity from `id` at `now` (#529).
    pub fn activity(&mut self, id: &str, now: u64) {
        if let Some(p) = self.get_mut(id) {
            p.last_seen = Some(now);
            p.last_activity = Some(now);
            p.disconnected_at = None;
        }
    }

    /// Record that the hub observed `id`'s link end at `now` (#529).
    pub fn disconnect(&mut self, id: &str, now: u64) {
        if let Some(p) = self.get_mut(id) {
            p.disconnected_at = Some(now);
        }
    }

    /// The last confirmed activity, falling back to `last_seen` for registries
    /// written by older hubs.
    #[must_use]
    pub fn last_confirmed(peer: &Peer) -> Option<u64> {
        peer.last_activity.or(peer.last_seen)
    }
}
