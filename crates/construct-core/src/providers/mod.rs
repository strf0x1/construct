//! Named providers: `[providers.<name>]` tables, the built-in presets, and
//! how a model selector picks one (ADR 0027).
//!
//! The design choice: a selector is resolved without looking at any fetched
//! model list. A first segment that names a configured provider picks it and
//! the rest is the id; anything else is a bare id, which goes to the one
//! provider whose catalog lists it, and to the implicit `default` provider
//! (the top-level fields) when none does. So the same config always routes
//! the same way, cached list or not.

use crate::endpoint::{self, Endpoint};
use crate::models::ModelEntry;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod resolve;

pub use crate::endpoint::{CacheMode, DEFAULT, Dialect, Effort, ProviderConfig, Reasoning};
pub use crate::models::Resolved;

/// How a provider's models and windows are learned (`llm::discover`).
/// `openai` reads `/models` (also vLLM's); `llama.cpp` adds the loaded
/// context from `/props`; `ollama` reads `/api/tags` and `/api/show`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Discover {
    #[default]
    #[serde(alias = "vllm")]
    Openai,
    #[serde(rename = "llama.cpp", alias = "llamacpp")]
    LlamaCpp,
    Ollama,
    Off,
}

impl Discover {
    /// The `discover` value as written in `config.toml` and CLI output.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Openai => "openai",
            Self::LlamaCpp => "llama.cpp",
            Self::Ollama => "ollama",
            Self::Off => "off",
        }
    }
}

/// One `[providers.<name>]` table. Everything is optional for a preset.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Provider {
    /// Up to and including `/v1`. A preset knows its own.
    pub base_url: String,
    /// The secret holding the key. Absent: the preset's, none for a local
    /// address (loopback, LAN, tailnet), else `<NAME>_API_KEY`. `""` means
    /// keyless.
    pub api_key_secret: Option<String>,
    /// Extra headers sent to this provider's endpoint.
    pub headers: BTreeMap<String, String>,
    /// Overrides the endpoint's request dialect.
    pub dialect: Option<Dialect>,
    /// Overrides the endpoint's prompt-cache breakpoint mode.
    pub cache: Option<CacheMode>,
    /// Overrides how reasoning is sent back to the provider.
    pub reasoning: Option<Reasoning>,
    /// As `[provider]`'s (ADR 0082).
    pub reasoning_effort: Option<Effort>,
    /// Whether an effort also toggles the server's thinking template switch.
    pub template_thinking: Option<bool>,
    /// Whether the server pre-fills an inline thinking marker.
    pub prefilled_think: bool,
    /// Cap echoed reasoning bytes per assistant message.
    pub reasoning_max_bytes: Option<usize>,
    /// Top-p sampling override.
    pub top_p: Option<f32>,
    /// Minimum-p sampling override.
    pub min_p: Option<f32>,
    /// Presence-penalty override.
    pub presence_penalty: Option<f32>,
    /// Whether to request stream usage on this provider.
    pub stream_usage: Option<bool>,
    /// Whether to send a stable `prompt_cache_key` to this provider.
    pub prompt_cache_key: Option<bool>,
    /// Whether to salvage XML/prose tool calls this server fails to parse.
    pub salvage_tool_calls: bool,
    /// Extra top-level request body fields sent to this provider.
    pub extra_body: BTreeMap<String, serde_json::Value>,
    /// Seconds the stream may go silent after starting before the call fails.
    pub idle_timeout: Option<u64>,
    /// Seconds to wait for the response and its first bytes.
    pub first_byte_timeout: Option<u64>,
    /// How to learn its models and their windows; `off` asks nothing.
    pub discover: Discover,
    /// Defaults for this provider's models, under any model entry. A
    /// `context_window` here wins over a discovered one.
    pub context_window: Option<u32>,
    /// Default output cap for this provider's models.
    pub max_tokens: Option<u32>,
    /// This provider's catalog. An entry here is served by the provider, so
    /// it names no `base_url` or `api_key_secret` of its own.
    pub models: BTreeMap<String, ModelEntry>,
    /// What discovery found (`llm::overlay::overlay`); `models` wins an id
    /// in both, and resolution never looks here (decision 5).
    #[serde(skip)]
    pub discovered: BTreeMap<String, ModelEntry>,
    /// How the last fetches of that list went (`llm::overlay`).
    #[serde(skip)]
    pub reach: Reach,
}

/// What the last attempts to fetch a provider's list found, as its cache
/// file records them. Read, never probed for: startup discovery is the
/// only thing that asks the server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reach {
    /// Unix seconds of the last fetch that worked.
    pub fetched_at: Option<u64>,
    /// Unix seconds and cause of the last one that failed, when it came after.
    pub failed: Option<(u64, String)>,
}

/// A built-in provider: one row of data, never a code path.
struct Preset {
    name: &'static str,
    base_url: &'static str,
    secret: &'static str,
    dialect: Dialect,
    /// Ids under this prefix are the provider's own routers, and a rest with
    /// no `/` is one of them (`openrouter/free`).
    routers: Option<&'static str>,
}

const PRESETS: &[Preset] = &[Preset {
    name: "openrouter",
    base_url: "https://openrouter.ai/api/v1",
    secret: "OPENROUTER_API_KEY",
    dialect: Dialect::OpenRouter,
    routers: Some("openrouter/"),
}];

fn preset(name: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.name == name)
}

/// Whether `name` is a built-in preset, whose key name is the preset's own.
pub(crate) fn is_preset(name: &str) -> bool {
    preset(name).is_some()
}

impl Provider {
    /// The endpoint `name`'s requests go to.
    pub fn endpoint(&self, name: &str) -> Endpoint {
        let p = preset(name);
        let base_url = if self.base_url.is_empty() { p.map_or("", |p| p.base_url) } else { &self.base_url };
        let secret = match (&self.api_key_secret, p) {
            (Some(s), _) => s.clone(),
            (None, Some(p)) => p.secret.to_string(),
            // A server on this machine or the LAN usually takes no key: the
            // same rule as the local default endpoint (ADR 0103).
            (None, None) if endpoint::local(base_url) => String::new(),
            (None, None) => format!("{}_API_KEY", name.to_uppercase().replace('-', "_")),
        };
        let provider = ProviderConfig {
            dialect: self.dialect.or(p.map(|p| p.dialect)).unwrap_or_default(),
            cache: self.cache.unwrap_or_default(),
            reasoning: self.reasoning.unwrap_or_default(),
            reasoning_effort: self.reasoning_effort.unwrap_or_default(),
            template_thinking: self.template_thinking.unwrap_or_default(),
            prefilled_think: self.prefilled_think,
            reasoning_max_bytes: self.reasoning_max_bytes,
            top_p: self.top_p,
            min_p: self.min_p,
            presence_penalty: self.presence_penalty,
            stream_usage: self.stream_usage,
            prompt_cache_key: self.prompt_cache_key,
            salvage_tool_calls: self.salvage_tool_calls,
            extra_body: self.extra_body.clone(),
            idle_timeout: self.idle_timeout,
            first_byte_timeout: self.first_byte_timeout,
        };
        Endpoint::named(name, base_url, &secret, self.headers.clone(), provider)
    }

    /// Validate a provider declaration before it is written to the config.
    pub fn check(&self, name: &str) -> Result<()> {
        ensure!(
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
            "[providers.{name:?}]: a provider name is letters, digits, - and _"
        );
        ensure!(name != DEFAULT, "[providers.default]: `default` is the top-level endpoint; give this one a name");
        ensure!(
            !self.base_url.is_empty() || preset(name).is_some(),
            "[providers.{name}] needs a base_url (only {} are built in)",
            PRESETS.iter().map(|p| p.name).collect::<Vec<_>>().join(", ")
        );
        for (id, e) in &self.models {
            let at = format!("[providers.{name}.models.{id:?}]");
            ensure!(e.base_url.is_empty() && e.api_key_secret.is_empty(), "{at}: the provider's url and key serve it");
            e.check(id).map_err(|err| anyhow::anyhow!("{at}: {err}"))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn cfg(toml: &str) -> Config {
        let c: Config = toml::from_str(toml).unwrap();
        c.check_providers().unwrap();
        c
    }

    const TWO: &str = r#"
        [models."shared"]
        [providers.local]
        base_url = "http://127.0.0.1:8080/v1"
        [providers.local.models."qwen3-8b"]
        context_window = 32768
        [providers.local.models."shared"]
        [providers.gpubox]
        base_url = "http://10.0.0.5:8000/v1"
        [providers.gpubox.models."qwen3-8b"]
        [providers.openrouter]
    "#;

    fn r(provider: Option<&str>, id: &str) -> Resolved {
        Resolved { provider: provider.map(String::from), id: id.into() }
    }

    #[test]
    fn a_named_first_segment_picks_the_provider() {
        let c = cfg(TWO);
        assert_eq!(c.resolve("local/qwen3-8b").unwrap(), r(Some("local"), "qwen3-8b"));
        assert_eq!(c.resolve("gpubox/qwen3-8b").unwrap(), r(Some("gpubox"), "qwen3-8b"));
        assert_eq!(c.resolve("local/not-listed").unwrap(), r(Some("local"), "not-listed"), "listing is not required");
        assert_eq!(c.resolve("default/shared").unwrap(), r(None, "shared"));
    }

    #[test]
    fn openrouter_keeps_vendor_ids_and_reads_a_bare_rest_as_its_router() {
        let c = cfg(TWO);
        assert_eq!(c.resolve("openrouter/anthropic/claude-x").unwrap(), r(Some("openrouter"), "anthropic/claude-x"));
        assert_eq!(c.resolve("openrouter/free").unwrap(), r(Some("openrouter"), "openrouter/free"));
        assert_eq!(c.resolve("openrouter/openrouter/free").unwrap(), r(Some("openrouter"), "openrouter/free"));
        let without = cfg("");
        assert_eq!(without.resolve("openrouter/free").unwrap(), r(None, "openrouter/free"), "no provider: a bare id");
    }

    #[test]
    fn a_bare_id_goes_where_it_is_listed_or_to_default() {
        let c = cfg(TWO);
        assert_eq!(c.resolve("vendor/unknown").unwrap(), r(None, "vendor/unknown"));
        let only = cfg("[providers.local]\nbase_url = \"http://127.0.0.1:1/v1\"\n[providers.local.models.\"m\"]\n");
        assert_eq!(only.resolve("m").unwrap(), r(Some("local"), "m"));
    }

    #[test]
    fn an_ambiguous_bare_id_is_refused_with_the_candidates() {
        let c = cfg(TWO);
        let err = c.resolve("qwen3-8b").unwrap_err().to_string();
        assert!(err.contains("gpubox/qwen3-8b") && err.contains("local/qwen3-8b"), "{err}");
        let err = c.resolve("shared").unwrap_err().to_string();
        assert!(err.contains("default/shared") && err.contains("local/shared"), "{err}");
        let bad: Config = toml::from_str(&format!("model = \"qwen3-8b\"\n{TWO}")).unwrap();
        assert!(bad.check_providers().unwrap_err().to_string().starts_with("model: "));
    }

    #[test]
    fn keys_default_by_preset_by_local_address_and_by_name() {
        let c = cfg(TWO);
        let ep = |n: &str| c.providers[n].endpoint(n);
        assert_eq!(ep("openrouter").base_url, "https://openrouter.ai/api/v1");
        assert_eq!(ep("openrouter").key_secret(), Some("OPENROUTER_API_KEY"));
        assert_eq!(ep("openrouter").wire_dialect().0, Dialect::OpenRouter);
        assert_eq!(ep("local").key_secret(), None, "a loopback server is keyless unless it says so");
        assert_eq!(ep("gpubox").key_secret(), None, "a LAN server is keyless unless it says so (ADR 0103)");
        let keyless = cfg("[providers.lan-box]\nbase_url = \"http://10.0.0.9/v1\"\napi_key_secret = \"\"\n");
        assert_eq!(keyless.providers["lan-box"].endpoint("lan-box").key_secret(), None);
        // A LAN, tailnet or link-local address is local like loopback (ADR 0103).
        for url in ["http://10.0.0.9/v1", "http://192.168.1.5:8000/v1", "http://100.84.116.80:8888/v1"] {
            let lan = cfg(&format!("[providers.lan-box]\nbase_url = \"{url}\"\n"));
            assert_eq!(lan.providers["lan-box"].endpoint("lan-box").key_secret(), None, "{url}");
        }
        // A hostname is never guessed local: it takes the name's key unless it says otherwise.
        let named = cfg("[providers.lan-box]\nbase_url = \"http://gpubox.lan:8000/v1\"\n");
        assert_eq!(named.providers["lan-box"].endpoint("lan-box").key_secret(), Some("LAN_BOX_API_KEY"));
    }

    #[test]
    fn a_provider_name_that_hides_listed_ids_is_reported_once_per_list() {
        let entry = ModelEntry::default;
        let mut c = cfg("[providers.minimax]\nbase_url = \"http://127.0.0.1:1/v1\"\n\
             [providers.qwen]\nbase_url = \"http://127.0.0.1:2/v1\"\n\
             [providers.openrouter]\n");
        assert!(c.shadowed().is_empty(), "nothing listed, nothing hidden");
        for id in ["minimax/m1", "minimax/m2", "openrouter/free", "anthropic/x"] {
            c.discovered.insert(id.into(), entry());
        }
        c.providers.get_mut("qwen").unwrap().discovered.insert("qwen/qwen3".into(), entry());
        let w = c.shadowed();
        assert_eq!(w.len(), 2, "{w:#?}");
        assert!(
            w[0].starts_with("provider \"minimax\"") && w[0].contains("2 id(s) in default's models (e.g. minimax/m1)")
        );
        assert!(w[0].contains("default/minimax/m1"), "{}", w[0]);
        assert!(w[1].contains("in qwen's models (e.g. qwen/qwen3)") && w[1].contains("qwen/qwen/qwen3"), "{}", w[1]);
    }

    #[test]
    fn mistakes_name_the_table() {
        let bad = |toml: &str| toml::from_str::<Config>(toml).unwrap().check_providers().unwrap_err().to_string();
        assert!(bad("[providers.x]\n").contains("[providers.x] needs a base_url"));
        assert!(bad("[providers.default]\nbase_url = \"http://a/v1\"\n").contains("top-level"));
        assert!(bad("[providers.\"a/b\"]\nbase_url = \"http://a/v1\"\n").contains("a provider name"));
        let entry = "[providers.x]\nbase_url = \"http://a/v1\"\n[providers.x.models.m]\nbase_url = \"http://b/v1\"\n";
        assert!(bad(entry).contains("[providers.x.models.\"m\"]"));
        assert!(toml::from_str::<Config>("[providers.x]\nbase_ur = \"\"\n").is_err(), "typos are refused");
    }

    #[test]
    fn select_saved_model_qualifies_and_rejects_missing_providers() {
        let mut c = cfg(TWO);
        c.select_saved_model("qwen3-8b", Some("local")).unwrap();
        assert_eq!(c.model, "local/qwen3-8b");
        assert_eq!(c.provider_name().as_deref(), Some("local"));

        c.select_saved_model("openrouter/free", Some("openrouter")).unwrap();
        assert_eq!(c.model, "openrouter/free");

        // A bare id saved on `default` that a named provider now uniquely lists
        // is qualified back to `default/` instead of drifting to that provider.
        let mut only = cfg("[providers.local]\nbase_url = \"http://127.0.0.1:1/v1\"\n[providers.local.models.\"m\"]\n");
        only.select_saved_model("m", None).unwrap();
        assert_eq!(only.model, "default/m");
        assert_eq!(only.provider_name(), None);

        let err = c.select_saved_model("m", Some("gone")).unwrap_err().to_string();
        assert!(err.contains("saved model provider \"gone\" is unavailable"), "{err}");
    }
}
