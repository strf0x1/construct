//! Wire-shaping configuration for an endpoint (`ProviderConfig`, `Dialect`,
//! `CacheMode`, `Reasoning`, `Effort`). Plain data owned by `endpoint`;
//! `llm::dialect` turns these settings into body edits.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// `"echo"` sends an assistant's reasoning back under the key the server
/// streamed it in (DeepSeek and Kimi reject a tool-calling history without
/// it; OpenRouter needs `reasoning_details` to keep signed thinking).
/// `"current_turn"` keeps reasoning within the active user turn's tool-call
/// loop and strips it from prior turns so context stays lean. `"drop"` never
/// sends it, for a server that rejects the field. ADR 0044.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reasoning {
    #[default]
    Echo,
    #[serde(rename = "current_turn", alias = "current-turn")]
    CurrentTurn,
    Drop,
}

impl Reasoning {
    pub(super) fn is_echo(&self) -> bool {
        *self == Reasoning::Echo
    }
}

/// How hard a reasoning model thinks (ADR 0082). `"default"` sends nothing
/// and leaves it to the server; `"none"` asks for no reasoning at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    #[default]
    Default,
    None,
    Low,
    Medium,
    High,
}

impl Effort {
    pub const ALL: [Effort; 5] = [Effort::Default, Effort::None, Effort::Low, Effort::Medium, Effort::High];

    pub fn is_default(&self) -> bool {
        *self == Effort::Default
    }

    /// The name a config file and `/effort` use.
    pub fn name(self) -> &'static str {
        match self {
            Effort::Default => "default",
            Effort::None => "none",
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
        }
    }
}

/// `"auto"` picks by `base_url`: openrouter.ai is `"openrouter"`, anything
/// else `"openai"`, the plain dialect every compatible server speaks (local
/// servers, vLLM, DeepSeek, OpenAI). Name one when a proxy hides the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Dialect {
    #[default]
    Auto,
    #[serde(rename = "openai")]
    OpenAi,
    #[serde(rename = "openrouter")]
    OpenRouter,
}

/// `"auto"` marks prompt-cache breakpoints for models whose provider only
/// caches when asked (Anthropic and Gemini behind OpenRouter); `"off"` never
/// marks any. Providers that cache on their own are unaffected either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CacheMode {
    #[default]
    Auto,
    Off,
}

/// What the endpoint needs beyond the plain OpenAI body (`llm::dialect`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderConfig {
    /// Request dialect: `auto`, `openai` or `openrouter`.
    pub dialect: Dialect,
    /// Prompt-cache breakpoint mode: `auto` or `off`.
    pub cache: CacheMode,
    /// How reasoning is sent back to the provider: `echo`, `current_turn` or `drop`.
    #[serde(skip_serializing_if = "Reasoning::is_echo")]
    pub reasoning: Reasoning,
    /// Cap echoed reasoning bytes per assistant message; messages above the
    /// cap omit reasoning so runaway thinking does not bloat later turns.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_max_bytes: Option<usize>,
    /// How hard a reasoning model thinks on the main loop (ADR 0082).
    #[serde(skip_serializing_if = "Effort::is_default")]
    pub reasoning_effort: Effort,
    /// The server switches thinking in its chat template
    /// (`chat_template_kwargs.enable_thinking`), as vLLM, SGLang, llama.cpp
    /// and tensorfold do, so an effort also sets that switch (ADR 0082).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub template_thinking: bool,
    /// The server pre-fills an inline `<think>` and sends the closing marker in
    /// content. Route the leading content to reasoning unless thinking is off.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub prefilled_think: bool,
    /// Optional sampling parameters forwarded when configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f32>,
    /// Minimum probability sampling floor forwarded when set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_p: Option<f32>,
    /// Presence penalty forwarded when set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub presence_penalty: Option<f32>,
    /// Whether to include `stream_options.include_usage` (default true).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream_usage: Option<bool>,
    /// Send a session-stable `prompt_cache_key` for KV-cache routing (e.g.
    /// OpenAI / vLLM / SGLang). Default false so unknown servers stay clean.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_cache_key: Option<bool>,
    /// Opt-in salvage of XML/prose tool calls when a local server fails to
    /// parse them into structured `tool_calls`. Default false.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub salvage_tool_calls: bool,
    /// Extra top-level request body fields (e.g. `chat_template_kwargs`,
    /// `repeat_penalty`). Cannot overwrite `model`, `messages`, or `stream`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub extra_body: BTreeMap<String, serde_json::Value>,
    /// Seconds the stream may go silent once the model has started sending;
    /// then the call fails rather than hang the turn. Default 120.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub idle_timeout: Option<u64>,
    /// Seconds to wait for the response and its first bytes. A local server
    /// can read a long prompt this long in silence. Default 600.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_byte_timeout: Option<u64>,
}

impl ProviderConfig {
    /// Resolve `Dialect::Auto` against `base_url`: openrouter.ai speaks
    /// OpenRouter, any other host speaks plain OpenAI.
    pub fn resolve_dialect(&self, base_url: &str) -> Dialect {
        match self.dialect {
            Dialect::Auto if host(base_url).is_some_and(|h| h == "openrouter.ai" || h.ends_with(".openrouter.ai")) => {
                Dialect::OpenRouter
            }
            Dialect::Auto => Dialect::OpenAi,
            d => d,
        }
    }
}

/// The lowercase hostname of `url` without port, or `None` if it isn't one.
fn host(url: &str) -> Option<String> {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let authority = rest.split('/').next()?;
    let h = authority.rsplit_once(':').filter(|(a, _)| !a.ends_with(':')).map_or(authority, |(a, _)| a);
    (!h.is_empty()).then(|| h.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::Effort;

    #[test]
    fn an_efforts_name_is_its_config_spelling() {
        for e in Effort::ALL {
            assert_eq!(serde_json::to_value(e).unwrap(), e.name());
        }
    }
}
