//! One `[mcp.<name>]` entry: either a local stdio server spawned inside the
//! sandbox (`command`) or a remote Streamable HTTP / SSE server (`url`), plus
//! the permissions and secrets it alone receives.

use crate::home::Paths;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// An MCP server: either a local stdio server (`command`) running inside the
/// sandbox like a shell command, or a remote HTTP endpoint (`url`) speaking
/// Streamable HTTP with legacy HTTP+SSE fallback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpServer {
    /// Program to start for a stdio server (found on `PATH` inside the sandbox). Mutually exclusive with `url`.
    pub command: String,
    /// Arguments passed to `command`.
    pub args: Vec<String>,
    /// Literal variables set for a stdio server.
    pub env: BTreeMap<String, String>,
    /// Remote MCP endpoint URL (`http://` or `https://`) for Streamable HTTP (with legacy HTTP+SSE fallback). Mutually exclusive with `command`.
    pub url: String,
    /// Extra HTTP headers sent to a remote `url` server. Values are hidden from the model; prefer `bearer_secret` for tokens.
    pub headers: BTreeMap<String, String>,
    /// Secret name resolved like construct's own (environment, then keyring) and sent as `Authorization: Bearer <value>` to a remote `url` server.
    pub bearer_secret: Option<String>,
    /// One line on what the server is for; the model reads it in `enable_tools`.
    pub description: String,
    /// Extra paths this server may read (`~/` expands), on top of [sandbox].
    pub allow_read: Vec<String>,
    /// Extra paths this server may read and write.
    pub allow_write: Vec<String>,
    /// TCP connect and bind. On by default: most servers are API clients.
    pub network: bool,
    /// Secret names resolved like construct's own (environment, then the
    /// keyring) and passed to this server only. No other credential reaches it.
    pub secrets: Vec<String>,
    /// Seconds a tool call may go without a response or a progress
    /// notification before it is cancelled.
    pub timeout: u64,
}

impl Default for McpServer {
    fn default() -> Self {
        Self {
            command: String::new(),
            args: vec![],
            env: BTreeMap::new(),
            url: String::new(),
            headers: BTreeMap::new(),
            bearer_secret: None,
            description: String::new(),
            allow_read: vec![],
            allow_write: vec![],
            network: true,
            secrets: vec![],
            timeout: 300,
        }
    }
}

impl McpServer {
    /// Whether this entry connects to a remote HTTP endpoint instead of
    /// spawning a local stdio process.
    pub fn is_http(&self) -> bool {
        !self.url.trim().is_empty()
    }

    /// Check that `[mcp.<name>]` picks exactly one transport and uses valid
    /// settings for it.
    pub fn validate(&self, name: &str) -> Result<()> {
        let has_cmd = !self.command.trim().is_empty();
        let has_url = !self.url.trim().is_empty();
        match (has_cmd, has_url) {
            (true, true) => bail!("[mcp.{name}]: set either `command` (stdio) or `url` (HTTP), not both"),
            (false, false) => bail!("[mcp.{name}]: set either `command` (stdio) or `url` (HTTP)"),
            (false, true) => {
                let parsed = reqwest::Url::parse(self.url.trim())
                    .with_context(|| format!("[mcp.{name}]: invalid url {:?}", self.url))?;
                ensure!(
                    matches!(parsed.scheme(), "http" | "https") && parsed.has_host(),
                    "[mcp.{name}]: url must be an http:// or https:// URL with a host"
                );
            }
            (true, false) => {
                ensure!(
                    self.headers.is_empty() && self.bearer_secret.as_deref().is_none_or(|s| s.trim().is_empty()),
                    "[mcp.{name}]: `headers` and `bearer_secret` apply only to `url` servers"
                );
            }
        }
        Ok(())
    }
}

/// The `[mcp]` table as it is on disk now, through the same baked, stamped,
/// global and project layers as `Config::load` (#143, #583).
pub(super) fn load(paths: &Paths, cwd: Option<&Path>) -> Result<BTreeMap<String, McpServer>> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct McpLayer {
        mcp: BTreeMap<String, McpServer>,
    }
    let path = paths.config();
    let project = cwd.map(|cwd| crate::project::config_path(paths, cwd));
    let stamped = super::stamp::current()?;
    let mut merged = super::baked::load(&path, project.as_deref(), stamped.map(|s| &s.config))?;
    let mcp = merged.table.remove("mcp").unwrap_or_else(|| toml::Value::Table(toml::Table::new()));
    let mut table = toml::Table::new();
    table.insert("mcp".into(), mcp);
    let layer: McpLayer =
        toml::Value::Table(table).try_into().with_context(|| format!("in the [mcp] config ({})", path.display()))?;
    for (name, server) in &layer.mcp {
        check_server_name(name).with_context(|| format!("in {}", path.display()))?;
        server.validate(name).with_context(|| format!("in {}", path.display()))?;
    }
    Ok(layer.mcp)
}

/// A server name must survive inside a function name and split back out of
/// one: letters, digits, `-` and single `_`, at most 32 characters.
pub fn check_server_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name.len() <= 32
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            && !name.contains("__")
            && !name.starts_with('_')
            && !name.ends_with('_'),
        "[mcp.{name}]: a server name is 1-32 letters, digits, '-' or single '_' (it becomes part of tool names)"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_names_split_back_out() {
        for ok in ["context7", "my-server", "a_b"] {
            assert!(check_server_name(ok).is_ok(), "{ok}");
        }
        for bad in ["a__b", "_a", "a_", "has.dot", "", &"x".repeat(33)] {
            assert!(check_server_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn transport_fields_are_mutually_exclusive_and_validated() {
        let stdio = McpServer { command: "npx".into(), ..Default::default() };
        assert!(stdio.validate("ok").is_ok() && !stdio.is_http());

        let http = McpServer {
            url: "https://mcp.example.com/mcp".into(),
            bearer_secret: Some("MCP_TOKEN".into()),
            ..Default::default()
        };
        assert!(http.validate("ok").is_ok() && http.is_http());

        let neither = McpServer::default();
        assert!(neither.validate("empty").is_err());

        let both = McpServer { command: "npx".into(), url: "https://mcp.example.com/mcp".into(), ..Default::default() };
        assert!(both.validate("both").is_err());

        let bad_scheme = McpServer { url: "file:///tmp/mcp".into(), ..Default::default() };
        assert!(bad_scheme.validate("bad").is_err());

        let stdio_with_bearer =
            McpServer { command: "npx".into(), bearer_secret: Some("TOK".into()), ..Default::default() };
        assert!(stdio_with_bearer.validate("bad").is_err());
    }
}
