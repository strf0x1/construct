//! The `[jev]` table: TypeSafe's Jev classifier and learning endpoint.

use serde::{Deserialize, Serialize};

/// Jev (TypeSafe's System One model), which only the learning pass asks
/// (the per-turn router is gone, ADR 0081).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct JevConfig {
    /// "auto" asks Jev when TYPESAFE_API_KEY resolves; "off" never does, and
    /// the learning pass uses its local heuristics.
    pub mode: String,
    /// Jev model id; empty leaves the service default.
    pub model: String,
    /// TypeSafe Jev endpoint base URL.
    pub url: String,
}

impl Default for JevConfig {
    fn default() -> Self {
        Self { mode: "auto".into(), model: "jev-latest".into(), url: "https://api.typesafe.ai/v1/systemone".into() }
    }
}
