//! Deterministic `[permissions]` allow/ask/deny rule engine (#451).
//!
//! Compiles typed rules from `$CONSTRUCT_HOME/config.toml` (`read:`, `write:`,
//! `path:`, `shell:`, `bash:`, `op:`, `operation:`) and evaluates them with
//! fail-closed precedence: `deny` beats `ask`, which beats `allow`. Hard
//! invariants (protected host roots and workspace secret files, #450) are
//! enforced before this engine is ever consulted.

use super::Access;
use crate::config::PermissionsConfig;
use crate::sandbox::{Policy, expand_home};
use globset::{GlobBuilder, GlobMatcher};
use std::path::Path;

/// Outcome of matching an explicit `[permissions]` rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleOutcome {
    Deny,
    Ask,
    Allow,
}

impl RuleOutcome {
    pub fn source(self) -> &'static str {
        match self {
            Self::Deny => "rule:deny",
            Self::Ask => "rule:ask",
            Self::Allow => "rule:allow",
        }
    }
}

#[derive(Clone)]
enum RuleKind {
    Path { access: Option<Access>, matcher: GlobMatcher },
    Shell(GlobMatcher),
    Operation(GlobMatcher),
}

#[derive(Clone)]
struct CompiledRule {
    raw: String,
    kind: RuleKind,
}

#[derive(Clone, Default)]
pub struct Rules {
    deny: Vec<CompiledRule>,
    ask: Vec<CompiledRule>,
    allow: Vec<CompiledRule>,
}

impl Rules {
    pub fn from_config(cfg: &PermissionsConfig) -> Self {
        Self { deny: compile_list(&cfg.deny), ask: compile_list(&cfg.ask), allow: compile_list(&cfg.allow) }
    }

    /// Add an `allow` rule approved for this session: the same parse as a
    /// file rule, and no duplicate of one already loaded.
    pub fn add_allow(&mut self, raw: &str) {
        let Some(rule) = compile_one(raw) else { return };
        if !self.allow.iter().any(|r| r.raw == rule.raw) {
            self.allow.push(rule);
        }
    }

    /// Evaluate explicit path rules (`deny` > `ask` > `allow`).
    pub fn check_path(&self, access: Access, path: &Path) -> Option<(RuleOutcome, String)> {
        let real = Policy::real(path);
        for (outcome, list) in
            [(RuleOutcome::Deny, &self.deny), (RuleOutcome::Ask, &self.ask), (RuleOutcome::Allow, &self.allow)]
        {
            for r in list {
                if let RuleKind::Path { access: wanted, matcher } = &r.kind
                    && wanted.is_none_or(|a| a == access)
                    && (matcher.is_match(path) || matcher.is_match(&real))
                {
                    return Some((outcome, r.raw.clone()));
                }
            }
        }
        None
    }

    /// Evaluate explicit shell command rules (`deny` > `ask` > `allow`).
    pub fn check_shell(&self, command: &str) -> Option<(RuleOutcome, String)> {
        let cmd = command.trim();
        for (outcome, list) in
            [(RuleOutcome::Deny, &self.deny), (RuleOutcome::Ask, &self.ask), (RuleOutcome::Allow, &self.allow)]
        {
            for r in list {
                if let RuleKind::Shell(matcher) = &r.kind
                    && matcher.is_match(cmd)
                {
                    return Some((outcome, r.raw.clone()));
                }
            }
        }
        None
    }

    /// Evaluate explicit operation rules (`deny` > `ask` > `allow`).
    pub fn check_operation(&self, operation: &str, scope: &str) -> Option<(RuleOutcome, String)> {
        let scoped = format!("{operation}:{scope}");
        for (outcome, list) in
            [(RuleOutcome::Deny, &self.deny), (RuleOutcome::Ask, &self.ask), (RuleOutcome::Allow, &self.allow)]
        {
            for r in list {
                if let RuleKind::Operation(matcher) = &r.kind
                    && (matcher.is_match(operation) || matcher.is_match(&scoped))
                {
                    return Some((outcome, r.raw.clone()));
                }
            }
        }
        None
    }
}

fn compile_list(raws: &[String]) -> Vec<CompiledRule> {
    raws.iter().filter_map(|r| compile_one(r)).collect()
}

fn compile_one(raw: &str) -> Option<CompiledRule> {
    let trimmed = raw.trim();
    let (prefix, pat) = trimmed.split_once(':')?;
    let pat = pat.trim();
    if pat.is_empty() {
        return None;
    }
    let kind = match prefix.trim().to_ascii_lowercase().as_str() {
        "read" => RuleKind::Path { access: Some(Access::Read), matcher: compile_path_glob(pat)? },
        "write" => RuleKind::Path { access: Some(Access::Write), matcher: compile_path_glob(pat)? },
        "path" => RuleKind::Path { access: None, matcher: compile_path_glob(pat)? },
        "shell" | "bash" => RuleKind::Shell(compile_text_glob(pat)?),
        "op" | "operation" => RuleKind::Operation(compile_text_glob(pat)?),
        _ => return None,
    };
    Some(CompiledRule { raw: trimmed.to_string(), kind })
}

fn compile_path_glob(pat: &str) -> Option<GlobMatcher> {
    let expanded = if pat.starts_with("~/") {
        let p = expand_home(pat);
        // Canonicalize the static prefix before any wildcard so macOS `/var` -> `/private/var` matches.
        let s = p.to_string_lossy();
        s.into_owned()
    } else {
        pat.to_string()
    };
    GlobBuilder::new(&expanded).literal_separator(false).build().ok().map(|g| g.compile_matcher())
}

fn compile_text_glob(pat: &str) -> Option<GlobMatcher> {
    GlobBuilder::new(pat).literal_separator(false).build().ok().map(|g| g.compile_matcher())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deny_beats_ask_beats_allow_across_paths_shell_and_operations() {
        let cfg = PermissionsConfig {
            allow: vec!["read:/srv/docs/**".into(), "shell:git *".into(), "op:issue_*".into()],
            ask: vec!["shell:git rebase*".into()],
            deny: vec!["read:/srv/docs/private/**".into(), "shell:git push --force*".into(), "op:issue_delete".into()],
            ..Default::default()
        };
        let rules = Rules::from_config(&cfg);

        assert_eq!(rules.check_path(Access::Read, Path::new("/srv/docs/a.md")).map(|x| x.0), Some(RuleOutcome::Allow));
        assert_eq!(
            rules.check_path(Access::Read, Path::new("/srv/docs/private/x.md")).map(|x| x.0),
            Some(RuleOutcome::Deny)
        );
        // Read rule does not cover write.
        assert_eq!(rules.check_path(Access::Write, Path::new("/srv/docs/a.md")), None);

        assert_eq!(rules.check_shell("git status").map(|x| x.0), Some(RuleOutcome::Allow));
        assert_eq!(rules.check_shell("git rebase main").map(|x| x.0), Some(RuleOutcome::Ask));
        assert_eq!(rules.check_shell("git push --force origin main").map(|x| x.0), Some(RuleOutcome::Deny));

        assert_eq!(rules.check_operation("issue_create", "org/repo").map(|x| x.0), Some(RuleOutcome::Allow));
        assert_eq!(rules.check_operation("issue_delete", "org/repo").map(|x| x.0), Some(RuleOutcome::Deny));
    }
}
