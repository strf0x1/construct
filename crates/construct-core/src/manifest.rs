//! What produced a result: the build, the effective config and the tools.
//! Carried by every session's head event in the journal, sent as the first
//! event of a turn, and printed by `construct manifest` for the bench to record.
//! It takes the tool names, not the `tools::Catalog`: `Event` carries a
//! `Manifest`, and naming the catalog here tied the event vocabulary to the
//! whole tools layer.

use crate::config::{CacheMode, CompactionConfig, Config};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    pub git_sha: String,
    pub git_dirty: bool,
    /// Only from `construct manifest`: hashing a debug binary takes too long
    /// to do on every session start, and the git sha already names the build.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_sha256: Option<String>,
    /// Only from `construct manifest`: the binary's Cargo features (`full`,
    /// `lean`, `hub`, `peer`, ...), so a result or a size check can tell a
    /// build that links the hub from one that does not (ADR 0064, 0069).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
    /// Hash of the effective config (file plus environment overrides).
    pub config_sha256: String,
    pub tools: Vec<String>,
    /// Always "replace" now; kept so old results and journals still parse.
    pub editor: String,
    /// The `[context] strategy` that owns the message list (ADR 0042).
    #[serde(default)]
    pub context: String,
    /// `[tools.web] search`, so arms that differ only in the backend are told apart.
    #[serde(default)]
    pub web_search: String,
    pub model: String,
    /// The per-turn router's mode, in manifests from before ADR 0081. Never
    /// written now; kept so old journals read.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub router_mode: String,
    /// `[jev] mode`: whether the learning pass may ask Jev.
    #[serde(default)]
    pub jev_mode: String,
    /// The window compaction plans against, and its policy, so compaction
    /// arms are told apart. Absent in manifests from before the planner.
    #[serde(default)]
    pub context_window: u32,
    /// The output cap the model's catalog entry or the config sets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    #[serde(default)]
    pub compaction: CompactionConfig,
    /// The resolved request dialect (`llm::dialect`), and whether it may
    /// mark cache breakpoints.
    #[serde(default)]
    pub dialect: String,
    #[serde(default)]
    pub cache: CacheMode,
    /// The named provider serving `model`; absent for `default` (ADR 0027).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Which layer set `context_window` (`models::WindowSource::code`):
    /// `catalog`, `provider`, `discovered`, `config` or `default`. A window a
    /// provider states in an overflow error is the session's, not this.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub window_source: String,
    /// `[sandbox] memory_max` as configured, and the ceiling in bytes it
    /// resolves to on this machine (absent: no ceiling). ADR 0061.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub memory_max: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_max_bytes: Option<u64>,
    /// The `[sandbox] fallback` in force because this machine can't sandbox
    /// commands (`ask`, `off`, `refuse`); absent when it can. ADR 0086.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sandbox_fallback: String,
}

impl Manifest {
    /// The manifest of a session construct didn't run (an ACP agent from
    /// another vendor): only what the parent knows of it.
    pub fn foreign(cfg: &Config) -> Self {
        Self {
            version: env!("CARGO_PKG_VERSION").into(),
            git_sha: env!("CONSTRUCT_GIT_SHA").into(),
            git_dirty: env!("CONSTRUCT_GIT_DIRTY") == "true",
            binary_sha256: None,
            features: Vec::new(),
            config_sha256: sha256(&serde_json::to_vec(cfg).unwrap_or_default()),
            tools: vec![],
            editor: String::new(),
            context: String::new(),
            web_search: String::new(),
            model: String::new(),
            router_mode: String::new(),
            jev_mode: String::new(),
            context_window: 0,
            max_tokens: None,
            compaction: Default::default(),
            dialect: String::new(),
            cache: Default::default(),
            provider: None,
            window_source: String::new(),
            memory_max: String::new(),
            memory_max_bytes: None,
            sandbox_fallback: String::new(),
        }
    }

    pub fn new(cfg: &Config, tools: Vec<String>) -> Self {
        let provider = crate::llm::Provider::of(&cfg.endpoint());
        Self {
            version: env!("CARGO_PKG_VERSION").into(),
            git_sha: env!("CONSTRUCT_GIT_SHA").into(),
            git_dirty: env!("CONSTRUCT_GIT_DIRTY") == "true",
            binary_sha256: None,
            features: Vec::new(),
            config_sha256: sha256(&serde_json::to_vec(cfg).unwrap_or_default()),
            tools,
            editor: "replace".into(),
            context: cfg.context.strategy.clone(),
            web_search: cfg.tools.web.search.clone(),
            model: cfg.model.clone(),
            router_mode: String::new(),
            jev_mode: cfg.jev.mode.clone(),
            context_window: cfg.context_window,
            max_tokens: cfg.max_tokens,
            compaction: cfg.compaction.clone(),
            dialect: provider.name().into(),
            cache: provider.cache,
            provider: cfg.provider_name(),
            window_source: cfg.window_source().code().into(),
            memory_max: cfg.sandbox.memory_max.clone(),
            memory_max_bytes: cfg.sandbox.memory_max_bytes().ok().flatten(),
            sandbox_fallback: cfg.sandbox.fallback_in_force().map(|f| f.word().into()).unwrap_or_default(),
        }
    }

    /// Name the binary's Cargo features.
    pub fn with_features(mut self, features: &[&str]) -> Self {
        self.features = features.iter().map(|f| (*f).to_string()).collect();
        self
    }

    /// Add the running binary's hash.
    pub fn with_binary_hash(mut self) -> Self {
        self.binary_sha256 =
            std::env::current_exe().ok().and_then(|p| std::fs::read(p).ok()).map(|bytes| sha256(&bytes));
        self
    }
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}
