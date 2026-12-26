//! Which tools exist this session, and the knobs of the ones that have any.
//! Lives in `config` so a tool reads its settings from here rather than
//! `config` re-exporting a type from the module it configures (the same shape
//! `[learn]` had). The one wire name kept here is the search tool's default,
//! since `search_name` defaults to it; `tools::grep::Grep::NAME` is this.

use serde::{Deserialize, Serialize};

/// The content-search tool's wire name unless `[tools] search_name` says
/// otherwise (ADR 0024).
pub const SEARCH_TOOL: &str = "grep";

/// The default tool-surface selector: every available group is shown from the
/// first request and frozen for the session. Custom `initial` lists retain lazy
/// group growth for explicit experiments (issue #187).
pub const ALL_INITIAL: &str = "all";
pub const DEFAULT_INITIAL: &[&str] = &[ALL_INITIAL];
/// Everyday labels omitted from the status line's extra-group badge.
pub const DEFAULT_EVERYDAY: &[&str] = &["web", "memory", "history", "jobs"];

/// Which tools exist this session. A profile for an experiment is just a
/// config file with a different `[tools]` table.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolsConfig {
    /// Tool names that must not exist this session, even if the model asks.
    pub disabled: Vec<String>,
    /// The wire name of the content-search tool: only the name changes, never
    /// the schema or the description. A knob for measuring whether models
    /// reach for a tool by that name (docs/adr, issue #10).
    pub search_name: String,
    /// Web tool backend selection (`[tools.web]`).
    pub web: WebConfig,
    /// Shell tool limits (`[tools.shell]`).
    pub shell: super::ShellConfig,
    /// Code-mode tool mode (`[tools.codemode]`).
    pub codemode: CodeModeConfig,
    /// Tool groups on from the first request instead of when asked for
    /// (`web`, `memory`, `history`, `skills`, `developer`, `jobs`, ...).
    /// The default `all` shows every available group from the first request
    /// without `enable_tools` on the wire, caching definitions until a
    /// turn-boundary reload (MCP or live scripts) mutates the catalog. A
    /// custom list keeps lazy growth for explicit experiments; `[]` is
    /// core-only (ADR 0063, ADR 0104).
    pub initial: Vec<String>,
}

impl ToolsConfig {
    /// Whether this session uses the complete, session-invariant tool surface.
    pub fn fixed_surface(&self) -> bool {
        self.initial.len() == 1 && self.initial[0] == ALL_INITIAL
    }
    /// The name the system prompt should call the content-search tool, or
    /// `None` when the session has no such tool.
    pub fn search_tool(&self) -> Option<&str> {
        (!self.disabled.iter().any(|d| d == SEARCH_TOOL)).then_some(self.search_name.as_str())
    }
}

impl Default for ToolsConfig {
    fn default() -> Self {
        Self {
            disabled: vec![],
            search_name: SEARCH_TOOL.into(),
            web: WebConfig::default(),
            shell: Default::default(),
            codemode: CodeModeConfig::default(),
            initial: DEFAULT_INITIAL.iter().map(|&s| s.into()).collect(),
        }
    }
}

/// Knobs for the web tools.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WebConfig {
    /// Which backend answers `web_search`: "auto" (the keyed backends in
    /// order Exa, Brave, Tavily, else DuckDuckGo) or one of "exa", "brave",
    /// "tavily", "ddg". A named backend is the only one tried.
    pub search: String,
}

impl Default for WebConfig {
    fn default() -> Self {
        Self { search: "auto".into() }
    }
}

/// Code mode (#267, ADR 0080): one tool that runs a short JS program over the
/// session's other tools, in builds with the `script` feature.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CodeModeConfig {
    /// "off" (the default: no such tool), "on" (offered beside the other
    /// tools from the first request) or "only" (offered in place of every
    /// tool a program may call, which the model then reaches only through
    /// it). `CONSTRUCT_TOOLS_CODEMODE` for one run.
    pub mode: String,
}

impl Default for CodeModeConfig {
    fn default() -> Self {
        Self { mode: "off".into() }
    }
}
