//! Ceilings on model calls over a sliding window (#418, ADR 0079): `[budget]`
//! for this process's own calls, and the table `[hub.budget]` and
//! `[hub.budgets.<peer>]` use (`hub.rs`). Plain data kept in `config`;
//! `crate::budget` does the counting.
//!
//! The design choice: an unset limit is no limit, and a peer's own table
//! replaces the hub default whole rather than merging with it, so what
//! applies to a peer is always one table a person can read.

use serde::{Deserialize, Serialize};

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bad_window_or_cost_is_named() {
        let bad: Budget = toml::from_str("window = \"soon\"\n").unwrap();
        assert!(bad.check("hub.budgets.pi").unwrap_err().starts_with("hub.budgets.pi.window"));
        let neg = Budget { usd: Some(-1.0), ..Budget::default() };
        assert!(neg.check("budget").unwrap_err().contains("non-negative"));
        assert!(toml::from_str::<Budget>("request = 5\n").is_err(), "a misspelt limit is not silently no limit");
    }
}
