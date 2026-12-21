//! The `[context]` and `[compaction]` tables: which strategy owns the message
//! list (ADR 0042) and when `compact` cuts history (ADR 0013).

use crate::endpoint::Effort;
use serde::{Deserialize, Serialize};

/// When and how history is cut to fit the context window (see `compact`).
/// Fractions are of the budget: the window less the output reserve.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CompactionConfig {
    /// Estimated prompt size, as a fraction of the budget, that triggers a cut.
    pub threshold: f32,
    /// What a cut must bring the estimate under.
    pub target: f32,
    /// Most recent rounds (an assistant message and its tool results) whose
    /// results are never elided.
    pub keep_results: usize,
    /// Most recent rounds kept verbatim when older history is summarized.
    pub keep_rounds: usize,
    /// Elide a result once it is this many rounds old, whatever the size.
    /// 0 turns it off: every age cut changes the cached prefix.
    pub age_rounds: usize,
    /// Model that writes summaries; empty means the run's model.
    pub model: String,
    /// How hard the summarizer thinks: `"none"` by default, since a thinking
    /// model can spend the whole summary limit reasoning (#452, ADR 0082).
    pub reasoning_effort: Effort,
    /// Fork same-model warm summaries onto the live conversation's full prefix
    /// (tools + system + messages) so prefix-caching providers serve the
    /// history from cache (ADR 0089). Default `true`; set `false` to opt out
    /// and always use the cold plain summarizer.
    pub fork: bool,
}

impl Default for CompactionConfig {
    fn default() -> Self {
        Self {
            threshold: 0.7,
            target: 0.5,
            keep_results: 2,
            keep_rounds: 4,
            age_rounds: 0,
            model: String::new(),
            reasoning_effort: Effort::None,
            fork: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextConfig {
    /// The strategy's name; unknown names fail when the agent is built.
    pub strategy: String,
    /// The `optchat` strategy's own settings (ADR 0043).
    pub optchat: OptchatConfig,
}

/// The `[context.optchat]` table (ADR 0043). `model` empty falls back to
/// `[compaction] model`, then to the run's model.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OptchatConfig {
    /// The summary model.
    pub model: String,
    /// The view's size ceiling, in bytes.
    pub high: u64,
    /// How many summarization calls run at once.
    pub concurrency: usize,
}

impl Default for OptchatConfig {
    fn default() -> Self {
        Self { model: String::new(), high: 128_000, concurrency: 8 }
    }
}

impl Default for ContextConfig {
    fn default() -> Self {
        Self { strategy: "compact".into(), optchat: OptchatConfig::default() }
    }
}

impl ContextConfig {
    /// `CONSTRUCT_CONTEXT_STRATEGY` overrides the file for one run.
    pub fn apply_env(&mut self) -> bool {
        if let Ok(v) = std::env::var("CONSTRUCT_CONTEXT_STRATEGY") {
            self.strategy = v;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optchat_defaults_are_the_documented_ones() {
        let cfg = OptchatConfig::default();
        assert_eq!(cfg.model, "");
        assert_eq!(cfg.high, 128_000);
        assert_eq!(cfg.concurrency, 8);
    }

    #[test]
    fn the_optchat_table_is_read_from_toml() {
        let cfg: ContextConfig = toml::from_str(
            r#"
strategy = "optchat"

[optchat]
model = "summarizer"
high = 64000
concurrency = 2
"#,
        )
        .expect("the [context] table");
        assert_eq!(cfg.strategy, "optchat");
        assert_eq!(cfg.optchat.model, "summarizer");
        assert_eq!(cfg.optchat.high, 64_000);
        assert_eq!(cfg.optchat.concurrency, 2);

        let bare: ContextConfig = toml::from_str("").expect("an absent table uses the defaults");
        assert_eq!(bare.optchat.high, 128_000);
    }
}
