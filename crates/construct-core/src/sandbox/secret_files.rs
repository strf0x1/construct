//! Secret-file path matching for the unified sandbox deny list (#450).
//!
//! One matcher is consulted by `Policy::check_read`, `Policy::check_write`,
//! `sandbox::open`, `fs::walker` (`grep`/`glob`) and `permission::named` so
//! every file tool and shell pre-exec check obeys the exact same boundary.
//! Default patterns block `.env*` (exempting examples/templates), private
//! keys, credential stores and secret configs; `[sandbox] deny_read` in
//! `$CONSTRUCT_HOME/config.toml` layers extra globs or `!` negations on top.

use super::Policy;
use globset::GlobBuilder;
use std::path::{Path, PathBuf};

/// `.env.*` names that hold templates rather than live credentials.
const DOTENV_EXEMPT: &[&str] = &[".env.example", ".env.sample", ".env.template", ".env.dist"];

/// Exact basenames (case-insensitive) that hold credentials.
const EXACT_NAMES: &[&str] = &[".npmrc", ".netrc", ".pypirc"];

/// File extensions (case-insensitive) for keys and certificates.
const KEY_EXTS: &[&str] = &[".pem", ".key", ".p12", ".pfx"];

/// Extensions paired with `*secret*` in the basename.
const SECRET_CONFIG_EXTS: &[&str] = &[".yml", ".yaml", ".json", ".toml"];

/// Whether `path`'s basename is a denied `.env` file (`.env` or `.env.*`
/// excluding `.env.example`, `.env.sample`, `.env.template`, `.env.dist`).
pub fn is_dotenv_file(path: &Path) -> bool {
    let Some(name) = basename_lower(path) else { return false };
    (name == ".env" || name.starts_with(".env.")) && !DOTENV_EXEMPT.contains(&name.as_str())
}

/// Whether `path` matches the built-in secret-file deny patterns.
pub fn matches_default(path: &Path) -> bool {
    let Some(name) = basename_lower(path) else { return false };
    if is_dotenv_file(path) {
        return true;
    }
    if EXACT_NAMES.contains(&name.as_str()) {
        return true;
    }
    if KEY_EXTS.iter().any(|ext| name.ends_with(ext)) {
        return true;
    }
    if name.starts_with("id_rsa") || name.starts_with("id_ed25519") {
        return true;
    }
    if name.contains("credentials") && name.ends_with(".json") {
        return true;
    }
    if name.contains("secret") && SECRET_CONFIG_EXTS.iter().any(|ext| name.ends_with(ext)) {
        return true;
    }
    false
}

/// Whether `path` is denied by the built-in patterns plus `[sandbox] deny_read`
/// rules (where a leading `!` negates earlier matches, last match wins).
pub fn is_denied(path: &Path, extra_rules: &[String]) -> bool {
    let mut denied = matches_default(path);
    for raw in extra_rules {
        let rule = raw.trim();
        if rule.is_empty() {
            continue;
        }
        let (negated, pat) = match rule.strip_prefix('!') {
            Some(rest) => (true, rest.trim()),
            None => (false, rule),
        };
        if !pat.is_empty() && matches_glob(path, pat) {
            denied = !negated;
        }
    }
    denied
}

/// Validate `[sandbox] deny_read` entries from config.toml.
pub fn validate_rules(rules: &[String]) -> Result<(), String> {
    for raw in rules {
        let rule = raw.trim();
        let pat = rule.strip_prefix('!').unwrap_or(rule).trim();
        if pat.is_empty() {
            continue;
        }
        compile_glob(pat).map_err(|e| format!("[sandbox] deny_read pattern {raw:?}: {e}"))?;
    }
    Ok(())
}

fn basename_lower(path: &Path) -> Option<String> {
    path.file_name().and_then(|n| n.to_str()).map(str::to_ascii_lowercase)
}

fn compile_glob(pat: &str) -> Result<globset::GlobMatcher, globset::Error> {
    let normalized = if pat.contains('/') {
        if pat.starts_with('/') || pat.starts_with("**/") { pat.to_string() } else { format!("**/{pat}") }
    } else {
        pat.to_string()
    };
    Ok(GlobBuilder::new(&normalized).case_insensitive(true).literal_separator(false).build()?.compile_matcher())
}

fn matches_glob(path: &Path, pat: &str) -> bool {
    let Ok(matcher) = compile_glob(pat) else { return false };
    if pat.contains('/') {
        matcher.is_match(path)
    } else {
        path.file_name().is_some_and(|name| matcher.is_match(Path::new(name)))
    }
}

/// `$HOME/.ssh`, resolved; the one credential folder a prompt may offer as a
/// whole so `ssh` can use the user's config, known hosts and identity files.
pub fn ssh_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    Some(Policy::real(&home.join(".ssh")))
}

/// `p` inside `$HOME/.ssh`, the folder itself included.
pub fn in_ssh_dir(p: &Path) -> bool {
    ssh_dir().is_some_and(|root| Policy::real(p).starts_with(root))
}

/// The `$HOME/.ssh` folder to ask about when `p` lies inside it. Approving the
/// folder once covers config, known_hosts and identity files together.
pub fn ssh_approval(p: &Path) -> Option<PathBuf> {
    let root = ssh_dir()?;
    Policy::real(p).starts_with(&root).then_some(root)
}

impl Policy {
    /// Whether `p` (or its resolved target) is blocked by the secret-file deny
    /// list. Explicit file paths from `[sandbox] allow_read` / `allow_write`
    /// in `config.toml` and `!pattern` rules in `[sandbox] deny_read` opt out.
    /// So does an SSH path when `~/.ssh` (or a folder inside it) was explicitly
    /// approved: ssh has to read its private key, and the key still lives
    /// outside every default root.
    pub fn is_secret_denied(&self, p: &Path) -> bool {
        if self.off {
            return false;
        }
        let real = Self::real(p);
        if self.allow_files.iter().any(|f| f == &real || f == p) {
            return false;
        }
        if let Some(ssh) = ssh_dir()
            && real.starts_with(&ssh)
            && self.read.iter().chain(&self.write).any(|r| r.starts_with(&ssh) && real.starts_with(r))
        {
            return false;
        }
        is_denied(&real, &self.deny_read) || is_denied(p, &self.deny_read)
    }

    /// Whether `p` sits inside a root this policy lets tools read (ignoring
    /// the secret-file deny list). Used so `read`'s `.env` keys-only view
    /// never inspects files outside the workspace.
    pub fn in_allowed_read_root(&self, p: &Path) -> bool {
        if self.off {
            return true;
        }
        let r = Self::real(p);
        Self::under(&self.read, &r) || Self::under(&self.write, &r) || Self::under(&self.system, &r)
    }

    /// Whether `p` is a denied `.env*` file inside an allowed read root,
    /// eligible for `read`'s keys-only view (#450).
    pub fn is_dotenv_denied(&self, p: &Path) -> bool {
        self.is_secret_denied(p)
            && self.in_allowed_read_root(p)
            && (is_dotenv_file(p) || is_dotenv_file(&Self::real(p)))
    }
}

/// Only the variable names defined in a denied `.env*` file inside an allowed
/// read root (#450). Raw bytes never leave `sandbox`, and opening goes through
/// `open_beneath` + `O_NOFOLLOW` so symlink swaps are refused.
pub fn read_dotenv_keys(policy: &Policy, path: &Path) -> Result<Vec<String>, String> {
    if !policy.is_dotenv_denied(path) {
        return Err(policy.secret_denied(&Policy::real(path), "read"));
    }
    let bytes = super::open::read_dotenv_bytes(policy, path)?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(crate::guard::dotenv::parse_keys(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_patterns_match_secrets_and_exempt_examples() {
        for denied in [
            ".env",
            "/repo/.env",
            "/repo/.env.local",
            "/repo/.env.production",
            "/repo/.ENV",
            "/repo/cert.pem",
            "/repo/server.key",
            "/repo/store.p12",
            "/repo/bundle.pfx",
            "/repo/id_rsa",
            "/repo/id_rsa_deploy",
            "/repo/id_ed25519",
            "/repo/id_ed25519.bak",
            "/repo/.npmrc",
            "/repo/.netrc",
            "/repo/.pypirc",
            "/repo/google-credentials.json",
            "/repo/credentials.json",
            "/repo/secrets.yml",
            "/repo/app-secret.yaml",
            "/repo/my_secrets.json",
            "/repo/secrets.toml",
        ] {
            assert!(is_denied(Path::new(denied), &[]), "expected denied: {denied}");
        }

        for allowed in [
            "/repo/.env.example",
            "/repo/.env.sample",
            "/repo/.env.template",
            "/repo/.env.dist",
            "/repo/.env.EXAMPLE",
            "/repo/src/secrets.rs",
            "/repo/src/credentials.ts",
            "/repo/Cargo.toml",
            "/repo/config.toml",
            "/repo/README.md",
            "/repo/package.json",
        ] {
            assert!(!is_denied(Path::new(allowed), &[]), "expected allowed: {allowed}");
        }
    }

    #[test]
    fn extra_rules_add_denies_and_negations_override() {
        let rules = vec!["*.vault".into(), "private/**".into(), "!.env.test".into()];
        assert!(is_denied(Path::new("/repo/prod.vault"), &rules));
        assert!(is_denied(Path::new("/repo/private/token.txt"), &rules));
        assert!(!is_denied(Path::new("/repo/.env.test"), &rules));
        assert!(is_denied(Path::new("/repo/.env.local"), &rules));
        // Later rule wins over earlier negation.
        let rules2 = vec!["!*.key".into(), "prod.key".into()];
        assert!(!is_denied(Path::new("/repo/dev.key"), &rules2));
        assert!(is_denied(Path::new("/repo/prod.key"), &rules2));
    }
}
