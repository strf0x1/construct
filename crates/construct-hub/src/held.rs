//! Webhooks held for a peer that is offline (#420), for routes with
//! `offline = "queue"`: at most `HELD_MAX` per peer, each until its route's
//! `queue_ttl`, handed to the peer's link when it is next attached.
//!
//! The design choice: held in memory only. A webhook is something happening
//! now; one that waited out a hub restart would wake a peer about a past
//! that the sender has likely retried since. A full queue refuses the newest
//! (`503`), so the sender sees it and its own retry applies.

use construct_peer::wake::Relayed;
use std::collections::{HashMap, VecDeque};

/// Webhooks held per peer at most.
pub(crate) const HELD_MAX: usize = 32;

#[derive(Default)]
pub(crate) struct Held(HashMap<String, VecDeque<(u64, Relayed)>>);

impl Held {
    /// Hold `w` for `peer` until `until` (unix seconds); false when full.
    pub(crate) fn push(&mut self, peer: &str, w: Relayed, until: u64, now: u64) -> bool {
        let q = self.0.entry(peer.to_string()).or_default();
        q.retain(|(t, _)| *t > now);
        if q.len() >= HELD_MAX {
            return false;
        }
        q.push_back((until, w));
        true
    }

    /// Everything held for `peer` that has not expired, oldest first.
    pub(crate) fn take(&mut self, peer: &str, now: u64) -> Vec<Relayed> {
        self.0.remove(peer).unwrap_or_default().into_iter().filter(|(t, _)| *t > now).map(|(_, w)| w).collect()
    }

    /// How many are held for `peer` and not yet expired.
    pub(crate) fn len(&self, peer: &str, now: u64) -> usize {
        self.0.get(peer).map_or(0, |q| q.iter().filter(|(t, _)| *t > now).count())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(id: &str) -> Relayed {
        Relayed {
            id: id.into(),
            trigger: "ci".into(),
            summary: String::new(),
            data: serde_json::Value::Null,
            dedup_key: None,
        }
    }

    #[test]
    fn held_webhooks_expire_cap_and_are_taken_once_in_order() {
        let mut h = Held::default();
        assert!(h.push("pi", w("old"), 100, 0));
        assert!(h.push("pi", w("a"), 500, 0));
        assert!(h.push("pi", w("b"), 500, 0));
        let ids: Vec<String> = h.take("pi", 200).into_iter().map(|w| w.id).collect();
        assert_eq!(ids, ["a", "b"], "the expired one is gone");
        assert!(h.take("pi", 200).is_empty(), "taken once");
        for i in 0..HELD_MAX {
            assert!(h.push("pc", w(&i.to_string()), 500, 0));
        }
        assert!(!h.push("pc", w("over"), 500, 0), "full refuses the newest");
        assert_eq!((h.len("pc", 0), h.len("pc", 600)), (HELD_MAX, 0));
    }
}
