//! Ceilings on model calls over a sliding window (#418, ADR 0079): `[budget]`
//! for this process's own calls, `[hub.budget]` for each peer's hub-proxied
//! calls and `[hub.budgets.<peer>]` to give one peer its own. Plain data
//! kept in `config`; `crate::budget` does the counting.
//!
//! The design choice: an unset limit is no limit, and a peer's own table
//! replaces the hub default whole rather than merging with it, so what
//! applies to a peer is always one table a person can read.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One set of ceilings over one window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Budget {
    /// The sliding window (`"10m"`, `"1h"`, `"1d"`).
    pub window: String,
    /// Model calls started in the window.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requests: Option<u64>,
    /// Prompt plus completion tokens, as the provider reported them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    /// US dollars, from the cost the provider reported; calls whose provider
    /// reports none count as nothing toward it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usd: Option<f64>,
}

impl Default for Budget {
    fn default() -> Self {
        Self { window: "1h".into(), requests: None, tokens: None, usd: None }
    }
}

impl Budget {
    /// No ceiling is set, so nothing is counted against it.
    #[must_use]
    pub fn is_unset(&self) -> bool {
        self.requests.is_none() && self.tokens.is_none() && self.usd.is_none()
    }

    /// The window in seconds; a window that does not parse is an hour.
    #[must_use]
    pub fn window_secs(&self) -> u64 {
        super::parse_duration(&self.window).map_or(3600, |d| d.as_secs().max(1))
    }

    /// Why this table cannot be used, if it cannot.
    pub fn check(&self, name: &str) -> Result<(), String> {
        super::parse_duration(&self.window).map_err(|e| format!("{name}.window: {e}"))?;
        if self.usd.is_some_and(|u| !u.is_finite() || u < 0.0) {
            return Err(format!("{name}.usd must be a non-negative number"));
        }
        Ok(())
    }
}

/// `[hub]`: what the hub applies to the peers it proxies for.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HubConfig {
    /// Every peer's ceiling, unless it has its own.
    pub budget: Budget,
    /// One peer's ceiling by id, in place of `budget`.
    pub budgets: BTreeMap<String, Budget>,
}

impl HubConfig {
    #[must_use]
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    /// The ceiling for `peer`.
    #[must_use]
    pub fn budget_for(&self, peer: &str) -> &Budget {
        self.budgets.get(peer).unwrap_or(&self.budget)
    }

    /// Why a table cannot be used, if one cannot.
    pub fn check(&self) -> Result<(), String> {
        self.budget.check("hub.budget")?;
        self.budgets.iter().try_for_each(|(id, b)| b.check(&format!("hub.budgets.{id}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_peers_own_table_replaces_the_default_whole() {
        let hub: HubConfig =
            toml::from_str("[budget]\nrequests = 100\ntokens = 50000\n[budgets.pi]\nwindow = \"10m\"\nrequests = 5\n")
                .unwrap();
        assert_eq!(hub.budget_for("other").requests, Some(100));
        let pi = hub.budget_for("pi");
        assert_eq!((pi.requests, pi.tokens, pi.window_secs()), (Some(5), None, 600));
        assert!(hub.check().is_ok());
        assert!(Budget::default().is_unset() && HubConfig::default().is_default());
    }

    #[test]
    fn a_bad_window_or_cost_is_named() {
        let bad: HubConfig = toml::from_str("[budgets.pi]\nwindow = \"soon\"\n").unwrap();
        assert!(bad.check().unwrap_err().starts_with("hub.budgets.pi.window"), "{:?}", bad.check());
        let neg = Budget { usd: Some(-1.0), ..Budget::default() };
        assert!(neg.check("budget").unwrap_err().contains("non-negative"));
        assert!(toml::from_str::<Budget>("request = 5\n").is_err(), "a misspelt limit is not silently no limit");
    }
}
