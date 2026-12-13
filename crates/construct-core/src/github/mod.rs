//! Host-side GitHub CLI credential broker and sandbox shim (#496, ADR 0086).
//!
//! The design choice: in `broker` (default) and `read-only` modes, the sandbox's
//! `PATH` gets a `gh` symlink to this binary (`shim`), which forwards `gh` calls
//! over a per-call Unix socket in `$TMPDIR` to a host handler (`broker`). The
//! host handler resolves credentials, enforces the session's snapshotted repo
//! allowlist and approval classes, runs real `gh` in an isolated scratch dir,
//! and redacts tokens from output before bytes return to the sandbox.

mod broker;
pub mod classify;
mod exec;
pub mod git;
mod protocol;
pub mod shim;

pub use broker::{CallBroker, DirectEnv, prepare_direct};
pub use git::{GitProxy, direct_git_env};

use crate::config::{GithubConfig, GithubMode, GithubToken};
use crate::sandbox::Policy;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Env var carrying the per-call broker Unix socket path into the sandbox.
pub const BROKER_ENV: &str = "CONSTRUCT_GH_BROKER";
/// Optional test override pointing at a fake `gh` binary on the host.
pub const GH_BIN_ENV: &str = "CONSTRUCT_GH_BIN";

/// Session-scoped GitHub broker policy: effective mode, token source, and the
/// repo allowlist snapshotted once at session startup so an agent cannot widen
/// its own scope by editing `.git/config` mid-session.
pub struct Session {
    mode: GithubMode,
    token: GithubToken,
    allow_all: bool,
    repos: Vec<String>,
    cached_token: Mutex<Option<String>>,
}

impl Session {
    /// Build a session's GitHub policy from `[github]` config and the workspace.
    /// In Deck tasks (`deck_github` or `DECK_MANAGED`), the local broker is off
    /// because Deck's gateway owns GitHub access.
    pub fn new(cfg: &GithubConfig, cwd: &Path, deck_github: bool) -> Self {
        let mode = if deck_github || crate::secrets::managed() { GithubMode::Off } else { cfg.mode };
        let (allow_all, repos) = if !cfg.repos.is_empty() {
            let any = cfg.repos.iter().any(|r| r.trim() == "*");
            let list = cfg.repos.iter().filter_map(|r| classify::normalize_repo(r)).collect();
            (any, list)
        } else {
            (false, snapshot_git_remotes(cwd))
        };
        Self { mode, token: cfg.token.clone(), allow_all, repos, cached_token: Mutex::new(None) }
    }

    /// Inactive session (used in tests or bare `Ctx::new`).
    pub fn off() -> Self {
        Self {
            mode: GithubMode::Off,
            token: GithubToken::default(),
            allow_all: false,
            repos: Vec::new(),
            cached_token: Mutex::new(None),
        }
    }

    pub fn mode(&self) -> GithubMode {
        self.mode
    }

    pub fn is_repo_allowed(&self, repo: &str) -> bool {
        if self.allow_all {
            return true;
        }
        self.repos.iter().any(|r| r.eq_ignore_ascii_case(repo))
    }

    pub fn default_repo(&self) -> Option<&str> {
        self.repos.first().map(String::as_str)
    }

    pub fn allowed_repos(&self) -> &[String] {
        &self.repos
    }

    /// Resolve the host GitHub token lazily and cache it for this session.
    pub fn resolve_token(&self, policy: &Policy) -> Result<String, String> {
        if let Some(tok) = self.cached_token.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return Ok(tok);
        }
        let tok = match &self.token {
            GithubToken::Secret { secret } => crate::secrets::optional(secret).ok_or_else(|| {
                format!(
                    "construct github broker: secret {secret:?} is not set; export it or run `construct secrets set {secret}`"
                )
            })?,
            GithubToken::Source(_) => resolve_host_gh_token(policy)?,
        };
        *self.cached_token.lock().unwrap_or_else(|e| e.into_inner()) = Some(tok.clone());
        Ok(tok)
    }
}

/// Resolve the host `gh` executable outside sandbox-writable roots so an agent
/// cannot plant a trojan `gh` in the workspace or `$TMPDIR`.
pub fn host_gh_bin(policy: &Policy) -> Result<PathBuf, String> {
    if let Ok(raw) = std::env::var(GH_BIN_ENV)
        && !raw.trim().is_empty()
    {
        let p = PathBuf::from(raw.trim());
        if p.is_file() {
            return Ok(p.canonicalize().unwrap_or(p));
        }
        return Err(format!("construct github broker: {GH_BIN_ENV} ({}) is not a file", p.display()));
    }
    let path_var = std::env::var_os("PATH").ok_or("construct github broker: PATH is unset")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join("gh");
        if !candidate.is_file() {
            continue;
        }
        let real = candidate.canonicalize().unwrap_or(candidate);
        if !policy.off && policy.write.iter().any(|w| real.starts_with(w)) {
            continue;
        }
        return Ok(real);
    }
    Err("construct github broker: `gh` was not found on the host PATH; install GitHub CLI or set [github] mode = \"off\"".into())
}

fn resolve_host_gh_token(policy: &Policy) -> Result<String, String> {
    if let Ok(env_tok) = std::env::var("GH_TOKEN").or_else(|_| std::env::var("GITHUB_TOKEN")) {
        let trimmed = env_tok.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    let gh = host_gh_bin(policy)?;
    let out = std::process::Command::new(&gh)
        .args(["auth", "token", "--hostname", "github.com"])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("construct github broker: failed to run {} auth token: {e}", gh.display()))?;
    if !out.status.success() {
        return Err(
            "construct github broker: host `gh` is not authenticated; run `gh auth login` or set [github] token in config.toml"
                .into(),
        );
    }
    let tok = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if tok.is_empty() {
        return Err("construct github broker: host `gh auth token` returned an empty token; run `gh auth login`".into());
    }
    Ok(tok)
}

/// Scrub both the active GitHub token (raw/base64/URL-encoded) and any standard
/// credential patterns before output crosses back into the sandbox.
pub fn redact(bytes: &[u8], token: &str) -> Vec<u8> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let extra = if token.len() >= 8 { vec![("GH_TOKEN".into(), token.to_string())] } else { Vec::new() };
    let redactor = crate::guard::Redactor::with_extra(None, extra);
    let text = String::from_utf8_lossy(bytes);
    let cleaned = redactor.redact(&text);
    if cleaned.count == 0 { bytes.to_vec() } else { cleaned.text.into_bytes() }
}

/// Parse GitHub remote slugs from the checkout's `.git/config` without spawning
/// `git`. Puts `origin` first if present, deduplicating case-insensitively.
fn snapshot_git_remotes(cwd: &Path) -> Vec<String> {
    let Some(cfg_path) = find_git_config(cwd) else { return Vec::new() };
    let Ok(text) = std::fs::read_to_string(cfg_path) else { return Vec::new() };
    parse_github_remotes(&text)
}

fn find_git_config(cwd: &Path) -> Option<PathBuf> {
    for dir in cwd.ancestors() {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            let cfg = dot_git.join("config");
            if cfg.is_file() {
                return Some(cfg);
            }
        } else if dot_git.is_file()
            && let Ok(content) = std::fs::read_to_string(&dot_git)
            && let Some(raw) = content.lines().next().and_then(|l| l.strip_prefix("gitdir:"))
        {
            let git_dir = dir.join(raw.trim());
            let common = std::fs::read_to_string(git_dir.join("commondir"))
                .ok()
                .map(|c| git_dir.join(c.trim()))
                .unwrap_or(git_dir);
            let cfg = common.join("config");
            if cfg.is_file() {
                return Some(cfg);
            }
        }
    }
    None
}

fn parse_github_remotes(config_text: &str) -> Vec<String> {
    let mut origin = Vec::new();
    let mut others = Vec::new();
    let mut current: Option<String> = None;
    for line in config_text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            current = trimmed.strip_prefix("[remote \"").and_then(|rest| rest.strip_suffix("\"]")).map(str::to_string);
            continue;
        }
        let Some(remote_name) = current.as_deref() else { continue };
        if let Some((k, v)) = trimmed.split_once('=')
            && k.trim().eq_ignore_ascii_case("url")
            && let Some(slug) = classify::normalize_repo(v.trim())
        {
            if remote_name == "origin" {
                origin.push(slug);
            } else {
                others.push(slug);
            }
        }
    }
    let mut out = Vec::new();
    for slug in origin.into_iter().chain(others) {
        if !out.iter().any(|existing: &String| existing.eq_ignore_ascii_case(&slug)) {
            out.push(slug);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_github_remotes_with_origin_first() {
        let cfg = r#"
[remote "upstream"]
    url = https://github.com/org/upstream.git
[remote "origin"]
    url = git@github.com:strf0x1/construct.git
[remote "other"]
    url = https://gitlab.com/foo/bar.git
"#;
        assert_eq!(parse_github_remotes(cfg), vec!["strf0x1/construct", "org/upstream"]);
    }

    #[test]
    fn redacts_exact_token_and_github_patterns() {
        let fake = "ghp_1234567890abcdefghij1234567890";
        let out = String::from_utf8(redact(format!("leaked {fake} ok").as_bytes(), fake)).unwrap();
        assert!(!out.contains(fake), "{out}");
        assert!(out.contains("REDACTED"), "{out}");
    }
}
