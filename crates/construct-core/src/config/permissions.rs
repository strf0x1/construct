//! `[permissions]`: session permission mode and deterministic allow/ask/deny
//! rules (#451).
//!
//! Only read from `$CONSTRUCT_HOME/config.toml` (plus baked/stamped layers and
//! `--mode`), never from agent-writable repo files (ADR 0079). Explicit rules
//! use typed prefixes (`read:`, `write:`, `path:`, `shell:`, `bash:`, `op:`,
//! `operation:`) and are validated when config loads.

use serde::{Deserialize, Serialize};

/// How aggressively `Perms` gates actions outside the fast-allow bucket (#451).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionMode {
    /// Sandbox-first defaults: prompt on outside paths, operations, and
    /// unambiguously catastrophic shell commands.
    #[default]
    Default,
    /// Auto-allow benign outside-workspace reads (excluding protected roots,
    /// secret files, and broad roots like `/` or `~`); gate Bucket 2 & 3
    /// risky commands, external writes, and host operations.
    Auto,
    /// Gate every non-Bucket-1 shell command, outside path, and operation.
    Strict,
}

impl PermissionMode {
    pub const ALL: [Self; 3] = [Self::Default, Self::Auto, Self::Strict];

    pub fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Auto => "auto",
            Self::Strict => "strict",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "default" => Ok(Self::Default),
            "auto" => Ok(Self::Auto),
            "strict" => Ok(Self::Strict),
            other => Err(format!("unknown permission mode {other:?}: expected default, auto, or strict")),
        }
    }

    pub fn is_default(&self) -> bool {
        matches!(self, Self::Default)
    }
}

/// How Tier 2 Jev safety classification runs on Bucket 3 (gray-zone) calls (#451).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClassifierMode {
    /// Disabled: deterministic Phase 1 rules and mode policy only.
    #[default]
    Off,
    /// Audit-only: run Jev asynchronously on Bucket 3 calls with zero blocking
    /// latency and log verdicts to `jev.log` without changing decisions.
    Shadow,
    /// Enforcing: call Jev synchronously on Bucket 3 calls in `auto` mode;
    /// auto-allow high-confidence benign calls and fail closed on risky,
    /// uncertain, slow, or unavailable responses.
    Enforce,
}

impl ClassifierMode {
    pub fn is_off(&self) -> bool {
        matches!(self, Self::Off)
    }
}

fn is_zero_usize(v: &usize) -> bool {
    *v == 0
}

/// Default per-turn classifier denial cap before escalating straight to the user.
pub const DEFAULT_CLASSIFIER_MAX_DENIALS: usize = 3;

/// `[permissions]` settings from `$CONSTRUCT_HOME/config.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PermissionsConfig {
    /// Default permission mode for sessions (`default`, `auto`, `strict`).
    #[serde(default, skip_serializing_if = "PermissionMode::is_default")]
    pub mode: PermissionMode,
    /// Tier 2 Jev classifier mode (`off` | `shadow` | `enforce`), default `off`.
    #[serde(default, skip_serializing_if = "ClassifierMode::is_off")]
    pub classifier: ClassifierMode,
    /// Max classifier denials in one turn before escalating to the user (0 = default 3).
    #[serde(default, skip_serializing_if = "is_zero_usize")]
    pub classifier_max_denials: usize,
    /// Explicit auto-allow rules (`read:<glob>`, `write:<glob>`, `path:<glob>`,
    /// `shell:<glob>`, `op:<name>`). Never overrides protected roots or secret files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<String>,
    /// Explicit always-ask rules (override `auto` mode and `allow` rules).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ask: Vec<String>,
    /// Explicit hard-deny rules (beat `ask`, `allow`, and `auto` mode).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deny: Vec<String>,
}

impl PermissionsConfig {
    pub fn is_default(&self) -> bool {
        self.mode.is_default()
            && self.classifier.is_off()
            && self.classifier_max_denials == 0
            && self.allow.is_empty()
            && self.ask.is_empty()
            && self.deny.is_empty()
    }

    pub fn max_denials(&self) -> usize {
        if self.classifier_max_denials == 0 { DEFAULT_CLASSIFIER_MAX_DENIALS } else { self.classifier_max_denials }
    }

    /// Check that every rule has a recognized prefix and valid glob pattern.
    pub fn validate(&self) -> Result<(), String> {
        for (list, rules) in [("allow", &self.allow), ("ask", &self.ask), ("deny", &self.deny)] {
            for raw in rules {
                validate_rule(list, raw)?;
            }
        }
        Ok(())
    }
}

fn validate_rule(list: &str, raw: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    let Some((kind, pat)) = trimmed.split_once(':') else {
        return Err(format!(
            "[permissions] {list} rule {raw:?}: expected `<kind>:<pattern>` (read, write, path, shell, bash, op, operation)"
        ));
    };
    let pat = pat.trim();
    if pat.is_empty() {
        return Err(format!("[permissions] {list} rule {raw:?}: empty pattern"));
    }
    match kind.trim().to_ascii_lowercase().as_str() {
        "read" | "write" | "path" | "shell" | "bash" | "op" | "operation" => {}
        other => {
            return Err(format!(
                "[permissions] {list} rule {raw:?}: unknown rule kind {other:?} (expected read, write, path, shell, bash, op, operation)"
            ));
        }
    }
    globset::GlobBuilder::new(pat)
        .case_insensitive(false)
        .build()
        .map_err(|e| format!("[permissions] {list} rule {raw:?}: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_modes_and_validates_rules() {
        assert_eq!(PermissionMode::parse("default"), Ok(PermissionMode::Default));
        assert_eq!(PermissionMode::parse("AUTO"), Ok(PermissionMode::Auto));
        assert_eq!(PermissionMode::parse("strict"), Ok(PermissionMode::Strict));
        assert!(PermissionMode::parse("yolo").is_err());

        let good = PermissionsConfig {
            mode: PermissionMode::Auto,
            allow: vec!["read:~/notes/**".into(), "shell:docker ps*".into(), "op:issue_create".into()],
            ask: vec!["shell:git rebase*".into()],
            deny: vec!["write:/etc/**".into(), "bash:rm -rf*".into()],
            ..Default::default()
        };
        assert_eq!(good.validate(), Ok(()));
        assert_eq!(good.max_denials(), DEFAULT_CLASSIFIER_MAX_DENIALS);
        assert_eq!(PermissionsConfig { classifier_max_denials: 5, ..Default::default() }.max_denials(), 5);
        assert!(PermissionsConfig::default().is_default());
        assert!(!PermissionsConfig { classifier: ClassifierMode::Shadow, ..Default::default() }.is_default());

        for bad in ["bare_pattern", "unknown:foo", "read:", "shell:[unclosed"] {
            let cfg = PermissionsConfig { allow: vec![bad.into()], ..Default::default() };
            assert!(cfg.validate().is_err(), "expected invalid: {bad}");
        }
    }
}
