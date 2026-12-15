//! Paths and settings. Everything lives under one home directory
//! ($CONSTRUCT_HOME, default ~/.construct) so a fresh home is a fresh harness.

pub use crate::endpoint::{CacheMode, Dialect, Effort, ProviderConfig, Reasoning};
pub use crate::home::{Paths, write_atomic};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

mod baked;
mod budget;
pub mod context;
pub mod deck;
mod github;
mod hub;
mod jobs;
pub mod learn;
mod llm;
mod mcp;
mod permissions;
mod sandbox;
mod script;
pub mod stamp;
mod tools;
mod tui;
mod wake;
pub use budget::Budget;
pub use github::{GithubConfig, GithubMode, GithubToken, valid_repo};
pub use hub::{HubConfig, WEBHOOK_BODY_MAX, Webhook};
pub use jobs::{JobsConfig, ShellConfig};
pub use llm::{Llm, LlmGateway};
pub use permissions::{ClassifierMode, DEFAULT_CLASSIFIER_MAX_DENIALS, PermissionMode, PermissionsConfig};
pub use sandbox::{
    Fallback as SandboxFallback, PROBE_ENV as SANDBOX_PROBE_ENV, SandboxConfig, missing as sandbox_missing,
    warning as sandbox_warning,
};
pub use script::{ScriptCodeConfig, ScriptConfig, ScriptToolsConfig, ScriptWakesConfig};
pub use tools::{CodeModeConfig, DEFAULT_INITIAL, SEARCH_TOOL, ToolsConfig, WebConfig};
pub use tui::{ReasoningMode, TuiConfig};
pub use wake::{WakeRuntimeConfig, WakeTriggerConfig, parse_duration, validate as validate_wakes};
pub use {context::CompactionConfig, context::ContextConfig, deck::DeckConfig, learn::LearnConfig, mcp::McpServer};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Any OpenAI-compatible endpoint, up to and including `/v1`.
    pub base_url: String,
    pub model: String,
    /// Name of the secret holding the endpoint key (resolved through secretspec).
    pub api_key_secret: String,
    /// Where a peer's model calls go: `local` or `hub` (`config/llm.rs`).
    #[serde(default, skip_serializing_if = "Llm::is_local")]
    pub llm: Llm,
    /// The hub gateway `construct peer` runs for `llm = "hub"`; never in a file.
    #[serde(skip)]
    pub llm_gateway: Option<LlmGateway>,
    pub max_tokens: Option<u32>,
    pub temperature: Option<f32>,
    /// Tool-call rounds per user turn before the agent must stop.
    pub max_steps: u32,
    /// Identical tool-call rounds in a row before the model is told it is
    /// looping; one more ends the turn. 0 turns the guard off.
    pub max_repeats: u32,
    /// Ask the model once before stopping if it edited files without running a
    /// verification command since its last edit (#452). Off by default so it
    /// can be A/B tested with `bench.py task --arm verify:'cfg:verify_edits = true'`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub verify_edits: bool,
    /// Tokens the model can take; compaction plans against this less the output reserve.
    pub context_window: u32,
    /// Whether the config file set `context_window` (the endpoint's list then supplies none).
    #[serde(skip)]
    pub window_pinned: bool,
    pub compaction: CompactionConfig,
    pub context: ContextConfig,
    pub memory: MemoryConfig,
    pub learn: LearnConfig,
    pub jev: JevConfig,
    pub sandbox: SandboxConfig,
    /// Permission mode and deterministic allow/ask/deny rules (#451). Skipped
    /// when default so an ordinary session's config hash stays unchanged.
    #[serde(default, skip_serializing_if = "PermissionsConfig::is_default")]
    pub permissions: PermissionsConfig,
    /// Host-side GitHub CLI broker and token scoping (#496, ADR 0086). Skipped
    /// when default so an ordinary session's config hash stays unchanged.
    #[serde(default, skip_serializing_if = "GithubConfig::is_default")]
    pub github: GithubConfig,
    pub tools: ToolsConfig,
    /// How the TUI presents the run (`[tui]`, #522). Skipped when default so
    /// an ordinary session's config hash stays unchanged.
    #[serde(default, skip_serializing_if = "TuiConfig::is_default")]
    pub tui: TuiConfig,
    /// Deck's boundary status endpoint, set by the VM runtime (`DECK_BOUNDARY_URL`).
    /// Absent outside a Deck task, which keeps the boundary tools out of the
    /// catalog; skipped when absent so an ordinary session's config hash does not change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deck: Option<DeckConfig>,
    /// Deck's GitHub gateway (`DECK_GITHUB_URL`); see `config/deck.rs`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_gateway: Option<String>,
    pub jobs: JobsConfig,
    /// Declarative wake triggers (`[[wakes]]`, ADR 0079). Skipped when empty so
    /// an ordinary session's config hash stays unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wakes: Vec<WakeTriggerConfig>,
    /// Process-wide wake runtime limits (`[wake]`, ADR 0079). Skipped when
    /// default so an ordinary session's config hash stays unchanged.
    #[serde(default, skip_serializing_if = "WakeRuntimeConfig::is_default")]
    pub wake: WakeRuntimeConfig,
    /// The ceilings the JS scripts run under (`[script]`, #436). Skipped
    /// when default so an ordinary session's config hash stays unchanged.
    #[serde(default, skip_serializing_if = "ScriptConfig::is_default")]
    pub script: ScriptConfig,
    /// A ceiling on this process's own model calls (`[budget]`, #418).
    /// Skipped when unset so an ordinary session's config hash stays unchanged.
    #[serde(default, skip_serializing_if = "Budget::is_unset")]
    pub budget: Budget,
    /// What a running `construct hub` applies to its peers (`[hub]`, #418).
    #[serde(default, skip_serializing_if = "HubConfig::is_default")]
    pub hub: HubConfig,
    pub mcp: BTreeMap<String, McpServer>,
    /// Extra headers sent with every model request.
    pub headers: BTreeMap<String, String>,
    pub provider: ProviderConfig,
    /// Named endpoints besides the top-level one (`providers.rs`, ADR 0027).
    pub providers: BTreeMap<String, crate::providers::Provider>,
    /// The model catalog (`models.rs`): what an id means here. The top-level
    /// `context_window`, `max_tokens`, endpoint and provider are the defaults
    /// for an id with no entry.
    pub models: BTreeMap<String, crate::models::ModelEntry>,
    /// The top-level values as they were before an entry covered them.
    #[serde(skip)]
    pub defaults: Option<Box<crate::models::Defaults>>,
    /// Entries read from the endpoint's own list (`llm::overlay::overlay`).
    /// Never written back, and `models` wins an id in both.
    #[serde(skip)]
    pub discovered: BTreeMap<String, crate::models::ModelEntry>,
    /// Which layer set each key (baked/stamped/file/env), for `construct config`.
    #[serde(skip)]
    pub provenance: baked::Sources,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryConfig {
    pub memory_chars: usize,
    pub user_chars: usize,
    /// Cap on the current repo's notes (`$CONSTRUCT_HOME/projects/<id>/NOTES.md`).
    pub project_chars: usize,
}

/// Jev (TypeSafe's System One model), which only the learning pass asks
/// (the per-turn router is gone, ADR 0081).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct JevConfig {
    /// "auto" asks Jev when TYPESAFE_API_KEY resolves; "off" never does, and
    /// the learning pass uses its local heuristics.
    pub mode: String,
    pub model: String,
    pub url: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            base_url: "https://openrouter.ai/api/v1".into(),
            model: "openrouter/free".into(),
            api_key_secret: "OPENAI_API_KEY".into(),
            max_tokens: None,
            temperature: None,
            max_steps: 400,
            max_repeats: 5,
            verify_edits: false,
            context_window: 131_072,
            window_pinned: false,
            compaction: CompactionConfig::default(),
            context: ContextConfig::default(),
            memory: MemoryConfig::default(),
            learn: LearnConfig::default(),
            jev: JevConfig::default(),
            sandbox: SandboxConfig::default(),
            permissions: PermissionsConfig::default(),
            github: GithubConfig::default(),
            tools: ToolsConfig::default(),
            tui: TuiConfig::default(),
            deck: None,
            github_gateway: None,
            llm: Llm::Local,
            llm_gateway: None,
            jobs: Default::default(),
            wakes: Vec::new(),
            wake: WakeRuntimeConfig::default(),
            script: ScriptConfig::default(),
            budget: Budget::default(),
            hub: HubConfig::default(),
            mcp: BTreeMap::new(),
            headers: BTreeMap::new(),
            provider: ProviderConfig::default(),
            providers: BTreeMap::new(),
            models: BTreeMap::new(),
            defaults: None,
            discovered: BTreeMap::new(),
            provenance: BTreeMap::new(),
        }
    }
}

impl Default for MemoryConfig {
    fn default() -> Self {
        // Hermes's defaults: small enough to stay in every prompt.
        Self { memory_chars: 2200, user_chars: 1375, project_chars: 1500 }
    }
}

impl Default for JevConfig {
    fn default() -> Self {
        Self { mode: "auto".into(), model: "jev-latest".into(), url: "https://api.typesafe.ai/v1/systemone".into() }
    }
}

impl Config {
    pub fn load(paths: &Paths) -> Result<Self> {
        let path = paths.config();
        // The baked and stamped layers sit under the file; env overrides sit
        // over all three. A broken stamp is an error here, before anything runs.
        let stamped = stamp::current()?;
        let mut merged = baked::load(&path, stamped.map(|s| &s.config))?;
        baked::apply_env(&mut merged);
        let mut cfg: Config = toml::Value::Table(merged.table)
            .try_into()
            .with_context(|| format!("in the merged config ({})", path.display()))?;
        cfg.window_pinned = merged.window_pinned;
        cfg.provenance = merged.provenance;
        cfg.context.apply_env();
        cfg.github.apply_env().map_err(anyhow::Error::msg).with_context(|| format!("in {}", path.display()))?;
        cfg.apply_deck_env();
        cfg.base_url = cfg.base_url.trim_end_matches('/').to_string();
        cfg.load_catalog(&paths.models())?;
        // The model's entry (limits, endpoint) is laid over the defaults here,
        // so every consumer sees the resolved values.
        cfg.check_providers().with_context(|| format!("in {}", path.display()))?;
        cfg.select_model(&cfg.model.clone())?;
        cfg.sandbox.memory_max_bytes().map_err(anyhow::Error::msg).with_context(|| format!("in {}", path.display()))?;
        cfg.sandbox
            .validate_deny_read()
            .and_then(|()| cfg.sandbox.validate_network())
            .and_then(|()| cfg.permissions.validate())
            .and_then(|()| cfg.github.validate())
            .map_err(anyhow::Error::msg)
            .with_context(|| format!("in {}", path.display()))?;
        for name in cfg.mcp.keys() {
            mcp::check_server_name(name).with_context(|| format!("in {}", path.display()))?;
        }
        wake::validate(&cfg.wake, &cfg.wakes)
            .and_then(|()| cfg.script.validate())
            .and_then(|()| cfg.budget.check("budget"))
            .and_then(|()| cfg.hub.check())
            .map_err(anyhow::Error::msg)
            .with_context(|| format!("in {}", path.display()))?;
        Ok(cfg)
    }

    /// The `[mcp]` table as it is on disk now, through the same baked,
    /// stamped and file layers as [`Config::load`] (#143). A running session
    /// calls this at turn boundaries so an added or edited server can be
    /// approved and swapped in without a restart.
    pub fn load_mcp(paths: &Paths) -> Result<BTreeMap<String, McpServer>> {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct McpLayer {
            mcp: BTreeMap<String, McpServer>,
        }
        let path = paths.config();
        let stamped = stamp::current()?;
        let mut merged = baked::load(&path, stamped.map(|s| &s.config))?;
        let mcp = merged.table.remove("mcp").unwrap_or_else(|| toml::Value::Table(toml::Table::new()));
        let mut table = toml::Table::new();
        table.insert("mcp".into(), mcp);
        let layer: McpLayer = toml::Value::Table(table)
            .try_into()
            .with_context(|| format!("in the [mcp] config ({})", path.display()))?;
        for name in layer.mcp.keys() {
            mcp::check_server_name(name).with_context(|| format!("in {}", path.display()))?;
        }
        Ok(layer.mcp)
    }

    /// The top-level endpoint, as `config.toml` declares it.
    pub fn declared_endpoint(&self) -> crate::endpoint::Endpoint {
        crate::endpoint::Endpoint::declared(
            &self.base_url,
            &self.api_key_secret,
            self.headers.clone(),
            self.provider.clone(),
        )
    }

    pub fn learn_model(&self) -> &str {
        if self.learn.model.is_empty() { &self.model } else { &self.learn.model }
    }
}
