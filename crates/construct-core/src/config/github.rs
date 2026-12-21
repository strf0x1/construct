//! `[github]`: protection level, token source, repository allowlist and
//! persistent write grants for the host-side `gh` broker (#496, ADR 0086).
//!
//! Only read from `$CONSTRUCT_HOME/config.toml` (plus baked/stamped layers and
//! `CONSTRUCT_GITHUB_MODE`), never from agent-writable repository files.

use serde::{Deserialize, Serialize};

/// How sandboxed shell commands reach GitHub credentials (#496, ADR 0086).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GithubMode {
    /// Host-side credential broker behind the `gh` shim: tokens never enter
    /// the sandbox; reads work silently, writes prompt, dangerous ops always ask.
    #[default]
    Broker,
    /// Brokered reads only; all writes are refused without prompting.
    ReadOnly,
    /// Opt-in escape hatch: inject the resolved token (`GH_TOKEN`) directly
    /// into the sandboxed shell with an isolated config dir in `$TMPDIR`.
    Direct,
    /// No GitHub credentials reach the shell (default inside Deck VMs).
    Off,
}

impl GithubMode {
    pub fn is_default(&self) -> bool {
        matches!(self, Self::Broker)
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "broker" => Ok(Self::Broker),
            "read-only" | "readonly" => Ok(Self::ReadOnly),
            "direct" => Ok(Self::Direct),
            "off" => Ok(Self::Off),
            other => {
                Err(format!("[github] mode = {other:?}: expected \"broker\", \"read-only\", \"direct\" or \"off\""))
            }
        }
    }
}

/// Where the host broker (or `direct` mode) obtains a GitHub token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum GithubToken {
    /// `"gh"` (default): ask the host's `gh auth token`.
    Source(String),
    /// `{ secret = "CONSTRUCT_GH_TOKEN" }`: resolve through secretspec / env.
    Secret { secret: String },
}

impl Default for GithubToken {
    fn default() -> Self {
        Self::Source("gh".into())
    }
}

impl GithubToken {
    pub fn is_default(&self) -> bool {
        matches!(self, Self::Source(s) if s.is_empty() || s.eq_ignore_ascii_case("gh"))
    }

    pub fn validate(&self) -> Result<(), String> {
        match self {
            Self::Source(s) if s.is_empty() || s.eq_ignore_ascii_case("gh") => Ok(()),
            Self::Source(other) => {
                Err(format!("[github] token = {other:?}: expected \"gh\" or {{ secret = \"ENV_VAR\" }}"))
            }
            Self::Secret { secret } if !secret.trim().is_empty() => Ok(()),
            Self::Secret { .. } => Err("[github] token.secret must not be empty".into()),
        }
    }
}

/// `[github]` settings from `$CONSTRUCT_HOME/config.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct GithubConfig {
    /// How sandboxed shell commands reach GitHub credentials (`broker`, `read-only`, `direct`, `off`).
    #[serde(default, skip_serializing_if = "GithubMode::is_default")]
    pub mode: GithubMode,
    /// Where the host broker (or `direct` mode) obtains a GitHub token.
    #[serde(default, skip_serializing_if = "GithubToken::is_default")]
    pub token: GithubToken,
    /// Allowed `owner/repo` entries (case-insensitive). Empty snapshots this
    /// checkout's GitHub remotes at session start; `"*"` allows any repository.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<String>,
    /// Persistent write grants (e.g. `"gh:write:owner/repo"`, `"pr_create"`),
    /// appended automatically when the user picks `Always`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
}

impl GithubConfig {
    pub fn is_default(&self) -> bool {
        self.mode.is_default() && self.token.is_default() && self.repos.is_empty() && self.allow.is_empty()
    }

    /// Apply `CONSTRUCT_GITHUB_MODE` for one run when set and non-empty.
    pub fn apply_env(&mut self) -> Result<bool, String> {
        if let Ok(raw) = std::env::var("CONSTRUCT_GITHUB_MODE")
            && !raw.trim().is_empty()
        {
            self.mode = GithubMode::parse(&raw)?;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn validate(&self) -> Result<(), String> {
        self.token.validate()?;
        for repo in &self.repos {
            let trimmed = repo.trim();
            if trimmed == "*" {
                continue;
            }
            if !valid_repo(trimmed) {
                return Err(format!("[github] repos entry {repo:?}: expected \"owner/repo\" or \"*\""));
            }
        }
        for grant in &self.allow {
            if grant.trim().is_empty() {
                return Err("[github] allow entry must not be empty".into());
            }
        }
        Ok(())
    }
}

/// Whether `s` is a valid GitHub `owner/repo` slug.
pub fn valid_repo(s: &str) -> bool {
    let Some((owner, name)) = s.split_once('/') else { return false };
    !owner.is_empty()
        && !name.is_empty()
        && !name.contains('/')
        && owner.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
        && owner != "."
        && owner != ".."
        && name != "."
        && name != ".."
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_broker_with_gh_token() {
        let cfg = GithubConfig::default();
        assert!(cfg.is_default());
        assert_eq!(cfg.mode, GithubMode::Broker);
        assert_eq!(cfg.token, GithubToken::Source("gh".into()));
        assert_eq!(cfg.validate(), Ok(()));
    }

    #[test]
    fn parses_toml_modes_and_token_forms() {
        let a: GithubConfig = toml::from_str(
            r#"
            mode = "read-only"
            token = { secret = "CONSTRUCT_GH_TOKEN" }
            repos = ["strf0x1/construct"]
            allow = ["gh:write:strf0x1/construct"]
            "#,
        )
        .unwrap();
        assert_eq!(a.mode, GithubMode::ReadOnly);
        assert_eq!(a.token, GithubToken::Secret { secret: "CONSTRUCT_GH_TOKEN".into() });
        assert_eq!(a.validate(), Ok(()));

        let b: GithubConfig = toml::from_str("mode = \"direct\"\ntoken = \"gh\"\nrepos = [\"*\"]\n").unwrap();
        assert_eq!(b.mode, GithubMode::Direct);
        assert_eq!(b.validate(), Ok(()));
    }

    #[test]
    fn rejects_invalid_repos_and_tokens() {
        let bad_repo = GithubConfig { repos: vec!["not-a-repo".into()], ..Default::default() };
        assert!(bad_repo.validate().is_err());
        let bad_slash = GithubConfig { repos: vec!["a/b/c".into()], ..Default::default() };
        assert!(bad_slash.validate().is_err());
        let bad_tok = GithubConfig { token: GithubToken::Source("env".into()), ..Default::default() };
        assert!(bad_tok.validate().is_err());
        let empty_secret = GithubConfig { token: GithubToken::Secret { secret: " ".into() }, ..Default::default() };
        assert!(empty_secret.validate().is_err());
    }
}
