//! The model's accounting: what a turn costs, and the window compaction plans
//! against. Kept out of the loop so a pricing or window change has one home.

use super::{Agent, Event, Events};
use crate::config::Config;
use crate::llm::Usage;

/// `optchat`'s view alone can reach about 32k tokens, so it is for large
/// windows only (ADR 0043 decision 1). `compact` has no such floor.
pub(super) fn check_window(strategy: &str, window: u64, model: &str) -> anyhow::Result<()> {
    if strategy == crate::context::OPTCHAT && window < 65536 {
        anyhow::bail!("context.optchat needs a context window of at least 65536 tokens; {model} has {window}");
    }
    Ok(())
}

/// Request bytes per prompt token a completed request measured, when it is
/// big enough to say: fixed overheads would skew a small one. The same ratio
/// sizes the next request and, on resume, the first one of the next turn.
pub(super) fn ratio(bytes: u64, prompt_tokens: u64) -> Option<f64> {
    (prompt_tokens >= 1024).then(|| (bytes as f64 / prompt_tokens as f64).clamp(1.0, 8.0))
}

/// The catalog's price for `model` stands in when the provider sent none.
pub(super) fn price(cfg: &Config, model: &str, u: &mut Usage) {
    if u.cost.is_none()
        && let Some(p) = cfg.lookup(model).and_then(|e| e.pricing)
    {
        u.cost = Some(p.cost(u.prompt_tokens, u.completion_tokens));
    }
}

impl Agent {
    /// A completed model call's usage: added to the turn and the session,
    /// measured for compaction and journaled. `sent` is the request's
    /// placeholder bytes and its images' estimated tokens, which the bytes
    /// per token ratio leaves out.
    pub(super) fn account(&mut self, u: &Usage, sent: (u64, u64), turn: &mut Usage, tx: &Events) {
        turn.add(u);
        self.usage.add(u);
        self.last_prompt_tokens = u.prompt_tokens;
        self.measure(sent.0, u.prompt_tokens.saturating_sub(sent.1));
        self.journal.emit(
            Event::Usage {
                prompt: u.prompt_tokens,
                completion: u.completion_tokens,
                cached: u.cached_tokens,
                cache_write: u.cache_write_tokens,
                cost: u.cost,
                served: u.served.clone(),
            },
            tx,
        );
    }

    /// Learn bytes per token from a request the provider counted. Small
    /// requests are skipped: fixed overheads would skew the ratio.
    pub(super) fn measure(&mut self, bytes: u64, prompt_tokens: u64) {
        if let Some(ratio) = ratio(bytes, prompt_tokens) {
            self.bytes_per_token = ratio;
        }
    }

    pub(super) fn price(&self, model: &str, u: &mut Usage) {
        price(&self.cfg, model, u);
    }

    /// The window a provider stated about this model wins while it is smaller
    /// than the configured one.
    pub(super) fn cfg_context_window(&self) -> u64 {
        self.window_seen.unwrap_or(u64::MAX).min(u64::from(self.cfg.context_window))
    }
}
