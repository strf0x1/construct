//! The hand-written model catalog: what a model id means to this harness
//! (its window, output cap, endpoint, price). Entries come from
//! `$CONSTRUCT_HOME/models.toml` and `[models.*]` in `config.toml`.
//!
//! The one design choice: the top-level `Config` fields stay the defaults,
//! and `Config::select_model` lays an entry's limits and temperature over them, remembering
//! what it covered. So a switch always lands on "defaults plus that entry",
//! whatever was selected before, and an id the catalog doesn't know gets the
//! defaults again. An entry's endpoint is never laid over anything:
//! `Config::endpoint` resolves it, with the entry's wire settings (ADR 0108),
//! on each call (ADR 0027). Field names follow OpenRouter's `/models` (`context_length`,
//! `top_provider.max_completion_tokens`, `pricing`) so a later auto-fill is a
//! straight mapping.

use crate::config::{CacheMode, Config, Dialect};
use crate::endpoint::{Effort, Endpoint, ProviderConfig, Reasoning};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

mod select;

/// The tag that says a model takes images: discovery sets it from a list's
/// input modalities, and a catalog entry can state it (ADR 0085).
pub const VISION: &str = "vision";
pub use select::{Defaults, WindowSource};

/// Where a selector goes: a named provider (`None` is `default`) and the id
/// the request carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub provider: Option<String>,
    pub id: String,
}

/// One catalog entry. Everything is optional: an entry names only what
/// differs from the top-level settings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelEntry {
    /// One line for the picker: `"Haiku 5.5 — fast recon"`.
    pub label: String,
    /// A longer note, shown beside the list.
    pub description: String,
    /// Short facts (`"reasoning"`, `"vision"`), shown as chips and searched.
    pub tags: Vec<String>,
    /// Other ids the model answers to, as the server's `/models` `aliases`
    /// field states them. They are searched and shown beside the model, never
    /// listed as rows of their own.
    pub aliases: Vec<String>,
    /// Tokens the model can take; compaction and the `ctx` meter plan
    /// against it. Absent means the top-level `context_window`.
    pub context_window: Option<u32>,
    /// Output cap per request. Absent means the top-level `max_tokens`.
    pub max_tokens: Option<u32>,
    /// A different endpoint for this model. It takes its own key and none
    /// of the defaults' credentials: the extra `headers` stay behind, and
    /// without `api_key_secret` the endpoint gets no key (a local server).
    pub base_url: String,
    /// The secret holding this model's endpoint key.
    pub api_key_secret: String,
    /// Request dialect override for this model's endpoint.
    pub dialect: Option<Dialect>,
    /// Prompt-cache breakpoint mode override for this model's endpoint.
    pub cache: Option<CacheMode>,
    /// Sampling temperature. Absent means the top-level `temperature`.
    pub temperature: Option<f32>,
    /// Top-p sampling override for this model.
    pub top_p: Option<f32>,
    /// Minimum-p sampling override for this model.
    pub min_p: Option<f32>,
    /// Presence-penalty override for this model.
    pub presence_penalty: Option<f32>,
    /// Overrides how this model's reasoning is sent back.
    pub reasoning: Option<Reasoning>,
    /// Overrides how hard this model thinks on the main loop (ADR 0082).
    pub reasoning_effort: Option<Effort>,
    /// Whether an effort also sets this model's chat-template thinking switch.
    pub template_thinking: Option<bool>,
    /// Whether this model's template pre-fills an inline thinking marker.
    pub prefilled_think: Option<bool>,
    /// Whether to salvage tool calls the server fails to parse for this model.
    pub salvage_tool_calls: Option<bool>,
    /// Extra request body fields for this model, merged into the provider's:
    /// a table adds to the table of the same name, any other value replaces it.
    pub extra_body: BTreeMap<String, serde_json::Value>,
    /// Used for the cost figure when the provider reports none.
    pub pricing: Option<Pricing>,
}

/// US dollars per million tokens (OpenRouter quotes per token; multiply by
/// 1e6 when filling these in from its `pricing`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pricing {
    /// US dollars per million prompt tokens.
    pub prompt: f64,
    /// US dollars per million completion tokens.
    pub completion: f64,
}

impl Pricing {
    /// What a request cost at these prices. Cached tokens are billed as
    /// plain input: an overestimate, which is the safer direction.
    pub fn cost(&self, prompt_tokens: u64, completion_tokens: u64) -> f64 {
        (prompt_tokens as f64 * self.prompt + completion_tokens as f64 * self.completion) / 1e6
    }
}

impl ModelEntry {
    pub(crate) fn check(&self, id: &str) -> Result<()> {
        ensure!(!id.trim().is_empty(), "a model id is empty");
        ensure!(self.context_window != Some(0), "[models.{id:?}] context_window must be more than 0");
        ensure!(self.max_tokens != Some(0), "[models.{id:?}] max_tokens must be more than 0");
        if let (Some(w), Some(m)) = (self.context_window, self.max_tokens) {
            ensure!(m < w, "[models.{id:?}] max_tokens ({m}) must be under context_window ({w})");
        }
        Ok(())
    }

    /// Apply what this entry sets of the top-level request settings.
    pub(super) fn apply_limits(
        &self,
        context_window: &mut u32,
        max_tokens: &mut Option<u32>,
        temperature: &mut Option<f32>,
    ) {
        if let Some(w) = self.context_window {
            *context_window = w;
        }
        if self.max_tokens.is_some() {
            *max_tokens = self.max_tokens;
        }
        *temperature = self.temperature.or(*temperature);
    }

    /// The endpoint this entry's model is served from, given the declared one.
    fn endpoint(&self, declared: Endpoint) -> Endpoint {
        declared.with_model_overrides(&self.base_url, &self.api_key_secret, |wire| self.tune(wire))
    }

    /// Lay the wire settings this entry names over its provider's (ADR 0108).
    fn tune(&self, wire: &mut ProviderConfig) {
        fn set<T: Copy>(to: &mut T, from: Option<T>) {
            *to = from.unwrap_or(*to);
        }
        set(&mut wire.dialect, self.dialect);
        set(&mut wire.cache, self.cache);
        set(&mut wire.reasoning, self.reasoning);
        set(&mut wire.reasoning_effort, self.reasoning_effort);
        set(&mut wire.template_thinking, self.template_thinking);
        set(&mut wire.prefilled_think, self.prefilled_think);
        set(&mut wire.salvage_tool_calls, self.salvage_tool_calls);
        wire.top_p = self.top_p.or(wire.top_p);
        wire.min_p = self.min_p.or(wire.min_p);
        wire.presence_penalty = self.presence_penalty.or(wire.presence_penalty);
        for (key, value) in &self.extra_body {
            merge(wire.extra_body.entry(key.clone()).or_default(), value);
        }
    }
}

/// Lay `over` on `base`: tables merge key by key, anything else is replaced.
fn merge(base: &mut serde_json::Value, over: &serde_json::Value) {
    match (base.as_object_mut(), over.as_object()) {
        (Some(base), Some(over)) => {
            for (key, value) in over {
                merge(base.entry(key.clone()).or_insert(serde_json::Value::Null), value);
            }
        }
        _ => *base = over.clone(),
    }
}

impl Config {
    /// Fold `models.toml` into `[models.*]`; on a clash `config.toml` wins,
    /// being the file the user edits for this machine.
    pub(crate) fn load_catalog(&mut self, file: &Path) -> Result<()> {
        let mut merged = read_file(file)?;
        merged.extend(std::mem::take(&mut self.models));
        for (id, e) in &merged {
            e.check(id).with_context(|| format!("in {} or config.toml", file.display()))?;
        }
        self.models = merged;
        Ok(())
    }
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct File {
    models: BTreeMap<String, ModelEntry>,
}

fn read_file(path: &Path) -> Result<BTreeMap<String, ModelEntry>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(toml::from_str::<File>(&text).with_context(|| format!("parsing {}", path.display()))?.models),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Whether `id` is one of OpenRouter's own routers (`openrouter/auto`,
/// `openrouter/free`): each request may be served by a different model, so
/// token counts, cache hits and the window are that model's, not the id's.
pub fn is_router(id: &str) -> bool {
    id.starts_with("openrouter/")
}

/// A window as a list shows it: `32.8k`, `200k`, `1M`, `1.1M`.
pub fn short_tokens(n: u64) -> String {
    match n {
        0 => "—".into(),
        1_000_000.. => format!("{}M", tenths(n as f64 / 1e6)),
        100_000.. => format!("{}k", n / 1000),
        1_000.. => format!("{}k", tenths(n as f64 / 1e3)),
        n => n.to_string(),
    }
}

/// One decimal, dropped when it is a zero.
fn tenths(x: f64) -> String {
    let s = format!("{x:.1}");
    s.strip_suffix(".0").map_or(s.clone(), String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_with(toml: &str) -> Config {
        let mut c: Config = toml::from_str(toml).unwrap();
        c.load_catalog(Path::new("/nonexistent/models.toml")).unwrap();
        c.select_model(&c.model.clone()).unwrap();
        c
    }

    const CATALOG: &str = r#"
        model = "big"
        context_window = 131072
        max_tokens = 4000
        [models.big]
        context_window = 1000000
        max_tokens = 32000
        [models.small]
        label = "Small"
        context_window = 32768
        base_url = "https://other.example/v1/"
        api_key_secret = "OTHER_KEY"
        dialect = "openai"
        [models.small.pricing]
        prompt = 1.0
        completion = 5.0
    "#;

    #[test]
    fn an_entry_covers_the_defaults_and_unknown_ids_get_them_back() {
        let mut c = cfg_with(CATALOG);
        assert_eq!((c.context_window, c.max_tokens), (1_000_000, Some(32000)));
        c.select_model("small").unwrap();
        assert_eq!(c.context_window, 32768);
        assert_eq!(c.max_tokens, Some(4000), "an entry that names no cap leaves the default");
        assert_eq!(c.endpoint().base_url, "https://other.example/v1");
        assert_eq!(c.endpoint().key_secret(), Some("OTHER_KEY"));
        c.select_model("some/other-id").unwrap();
        assert_eq!((c.context_window, c.max_tokens), (131_072, Some(4000)));
        assert_eq!(c.endpoint(), Config::default().declared_endpoint(), "the endpoint is back too");
        assert!(c.entry().is_none());
    }

    #[test]
    fn an_entrys_wire_settings_cover_its_providers_and_leave_with_the_model() {
        let mut c = cfg_with(
            r#"
            model = "lp/plain"
            temperature = 0.2
            [providers.lp]
            base_url = "http://127.0.0.1:1/v1"
            top_p = 0.9
            salvage_tool_calls = true
            reasoning = "drop"
            [providers.lp.extra_body]
            top_k = 40
            chat_template_kwargs = { preserve_thinking = true, style = "a" }
            [providers.lp.models."tuned"]
            temperature = 0.6
            min_p = 0.05
            salvage_tool_calls = false
            reasoning_effort = "high"
            [providers.lp.models."tuned".extra_body]
            top_k = 20
            chat_template_kwargs = { style = "b" }
        "#,
        );
        let plain = c.endpoint();
        c.select_model("lp/tuned").unwrap();
        let (ep, wire) = (c.endpoint(), c.endpoint().provider_config().clone());
        assert_ne!(ep, plain, "a switch between them needs a new client");
        assert_eq!((c.temperature, wire.top_p, wire.min_p), (Some(0.6), Some(0.9), Some(0.05)));
        assert!(!wire.salvage_tool_calls, "off here, on for the provider");
        assert_eq!((wire.reasoning, wire.reasoning_effort), (Reasoning::Drop, Effort::High));
        assert_eq!(
            serde_json::to_value(&wire.extra_body).unwrap(),
            serde_json::json!({ "top_k": 20, "chat_template_kwargs": { "preserve_thinking": true, "style": "b" } })
        );
        c.select_model("lp/plain").unwrap();
        assert_eq!((c.temperature, c.endpoint()), (Some(0.2), plain));
    }

    #[test]
    fn another_endpoint_without_a_secret_gets_no_key() {
        let mut c =
            cfg_with("api_key_secret = \"MAIN_KEY\"\n[models.local]\nbase_url = \"http://127.0.0.1:8080/v1\"\n");
        c.select_model("local").unwrap();
        assert_eq!(c.endpoint().key_secret(), None, "the default's secret is not sent to another host");
        assert!(c.endpoint().key().is_none(), "and neither is the OpenRouter fallback");
        assert_eq!(c.api_key_secret, "MAIN_KEY", "what config.toml declares is untouched");
    }

    #[test]
    fn another_endpoint_leaves_the_extra_headers_behind() {
        let mut c = cfg_with(&format!("{CATALOG}\n[headers]\nX-Title = \"construct\"\n"));
        c.select_model("small").unwrap();
        assert!(c.endpoint().headers.is_empty());
        c.select_model("big").unwrap();
        assert_eq!(c.endpoint().headers.len(), 1);
    }

    #[test]
    fn mistakes_in_the_file_are_named() {
        let bad = |toml: &str| {
            let mut c: Config = toml::from_str(toml).unwrap_or_default();
            c.load_catalog(Path::new("/nonexistent")).err().map(|e| format!("{e:#}"))
        };
        assert!(bad("[models.x]\ncontext_window = 0").unwrap().contains("context_window"));
        assert!(bad("[models.x]\ncontext_window = 1000\nmax_tokens = 2000").unwrap().contains("max_tokens"));
        assert!(toml::from_str::<Config>("[models.x]\ncontext_lenght = 5").is_err(), "typos are refused");
    }

    #[test]
    fn config_toml_wins_a_clash_with_models_toml() {
        let dir = std::env::temp_dir().join(format!("construct-models-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("models.toml");
        std::fs::write(&file, "[models.a]\nlabel = \"from file\"\n[models.b]\nlabel = \"only file\"\n").unwrap();
        let mut c: Config = toml::from_str("[models.a]\nlabel = \"from config\"").unwrap();
        c.load_catalog(&file).unwrap();
        assert_eq!(c.models["a"].label, "from config");
        assert_eq!(c.models["b"].label, "only file");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pricing_and_token_shapes() {
        assert_eq!(Pricing { prompt: 1.0, completion: 5.0 }.cost(2_000_000, 100_000), 2.5);
        assert_eq!(short_tokens(200_000), "200k");
        assert_eq!(short_tokens(1_048_576), "1M");
        assert_eq!(short_tokens(1_100_000), "1.1M");
        assert_eq!(short_tokens(131_072), "131k");
        assert_eq!(short_tokens(32_768), "32.8k");
        assert_eq!(short_tokens(0), "—");
    }

    #[test]
    fn a_model_sees_images_when_its_entry_or_its_providers_list_says_so() {
        let mut c = cfg_with(CATALOG);
        assert!(!c.sees_images());
        c.models.get_mut("big").unwrap().tags.push(VISION.into());
        assert!(c.sees_images(), "the user's tag");
        let mut c = cfg_with("model = \"lp/vl\"\n[providers.lp]\nbase_url = \"http://127.0.0.1:1/v1\"\n");
        assert!(!c.sees_images());
        let listed = ModelEntry { tags: vec![VISION.into()], ..ModelEntry::default() };
        c.providers.get_mut("lp").unwrap().discovered.insert("vl".into(), listed);
        assert!(c.sees_images(), "the list's input modalities");
    }
}
