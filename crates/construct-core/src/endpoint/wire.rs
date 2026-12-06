//! The settings that shape a request on the wire for one endpoint: which
//! dialect it speaks, whether it marks cache breakpoints, what happens to
//! echoed reasoning, and how hard a model is asked to think. Plain data for
//! `ProviderConfig`; `llm::dialect` turns them into body edits.

use serde::{Deserialize, Serialize};

/// `"echo"` sends an assistant's reasoning back under the key the server
/// streamed it in (DeepSeek and Kimi reject a tool-calling history without
/// it; OpenRouter needs `reasoning_details` to keep signed thinking).
/// `"drop"` never sends it, for a server that rejects the field. ADR 0044.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reasoning {
    #[default]
    Echo,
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
