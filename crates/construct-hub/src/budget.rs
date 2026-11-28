//! Each peer's model budget at the hub (#418): a `construct_core::budget`
//! meter per peer for its proxied calls, against `[hub.budget]` (or the
//! peer's own `[hub.budgets.<id>]`) in the host's config.
//!
//! The design choice: the meters belong to the hub, not to a link, so a peer
//! that drops and redials keeps the window it had; and they are never
//! written down, so a hub restart starts every peer's window afresh.

use construct_core::budget::{Meter, Spent, Use};
use construct_core::config::Budget;
use construct_core::llm::Usage;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Every peer's meter, by peer id.
#[derive(Default)]
pub(crate) struct Meters(HashMap<String, PeerMeter>);

#[derive(Default)]
struct PeerMeter {
    meter: Meter,
    /// The meter's name for each call in flight, by the link's call id.
    calls: HashMap<u64, u64>,
    refused: u64,
}

impl Meters {
    /// Let `peer`'s call `call` through `b` at `now`, or say why not; a
    /// refusal is counted.
    pub(crate) fn admit(&mut self, peer: &str, call: u64, b: &Budget, now: u64) -> Result<(), Spent> {
        let m = self.0.entry(peer.to_string()).or_default();
        match m.meter.admit(b, now) {
            Ok(seq) => {
                m.calls.insert(call, seq);
                Ok(())
            }
            Err(spent) => {
                m.refused += 1;
                Err(spent)
            }
        }
    }

    /// `peer`'s call `call` ended having used `usage`.
    pub(crate) fn settle(&mut self, peer: &str, call: u64, usage: Option<&Usage>) {
        let Some(m) = self.0.get_mut(peer) else { return };
        let Some(seq) = m.calls.remove(&call) else { return };
        let (tokens, usd) = usage.map_or((0, None), |u| (u.prompt_tokens + u.completion_tokens, u.cost));
        m.meter.settle(seq, tokens, usd);
    }

    /// How much of `b` `peer` has used, for `construct hub status`; `None`
    /// when `b` sets no ceiling.
    pub(crate) fn view(&self, peer: &str, b: &Budget, now: u64) -> Option<BudgetView> {
        if b.is_unset() {
            return None;
        }
        let m = self.0.get(peer);
        let used = m.map(|m| m.meter.used(b, now)).unwrap_or_default();
        let Use { requests, tokens, usd } = used;
        Some(BudgetView {
            window: b.window.clone(),
            requests: b.requests.map(|n| [requests, n]),
            tokens: b.tokens.map(|n| [tokens, n]),
            usd: b.usd.map(|n| [usd, n]),
            refused: m.map_or(0, |m| m.refused),
        })
    }
}

/// A peer's budget as `construct hub status` shows it: each ceiling as
/// `[used, limit]` over `window`, and how many calls it refused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BudgetView {
    pub window: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requests: Option<[u64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<[u64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usd: Option<[f64; 2]>,
    /// Calls refused since the hub started.
    #[serde(default)]
    pub refused: u64,
}

impl BudgetView {
    /// `budget 3/200 requests, 1200/50000 tokens per 1h, 2 refused`.
    #[must_use]
    pub fn render(&self) -> String {
        let mut parts = vec![];
        if let Some([u, n]) = self.requests {
            parts.push(format!("{u}/{n} requests"));
        }
        if let Some([u, n]) = self.tokens {
            parts.push(format!("{u}/{n} tokens"));
        }
        if let Some([u, n]) = self.usd {
            parts.push(format!("${u:.2}/${n:.2}"));
        }
        let refused = if self.refused > 0 { format!(", {} refused", self.refused) } else { String::new() };
        format!("budget {} per {}{refused}", parts.join(", "), self.window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_peer_keeps_its_window_and_refusals_are_counted() {
        let b = Budget { window: "1h".into(), requests: Some(2), tokens: Some(100), usd: None };
        let mut m = Meters::default();
        m.admit("pi", 1, &b, 0).unwrap();
        m.admit("pi", 2, &b, 0).unwrap();
        let u = Usage { prompt_tokens: 30, completion_tokens: 5, ..Usage::default() };
        m.settle("pi", 1, Some(&u));
        assert!(m.admit("pi", 3, &b, 10).is_err());
        assert!(m.admit("pc", 1, &b, 10).is_ok(), "another peer has its own window");
        let v = m.view("pi", &b, 10).unwrap();
        assert_eq!((v.requests, v.tokens, v.refused), (Some([2, 2]), Some([35, 100]), 1));
        assert_eq!(v.render(), "budget 2/2 requests, 35/100 tokens per 1h, 1 refused");
        assert_eq!(m.view("pi", &Budget::default(), 10), None, "no ceiling, nothing shown");
    }
}
