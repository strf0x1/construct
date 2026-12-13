//! Pure `gh` CLI argument parser and approval classifier (#496, ADR 0086).
//!
//! The design choice: every decision (refused subcommand, read vs write vs
//! dangerous, target repo, file-reading flags) is derived purely from `argv`
//! with fail-closed defaults: an unknown subcommand or non-GET `gh api` call
//! counts as a write, and sensitive subcommands (`auth`, `config`, `secret`,
//! `ssh-key`, `gpg-key`, `alias`, `extension`) are always refused.

mod api;
mod flags;

use crate::config::valid_repo;

/// Approval class of a `gh` invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Class {
    /// Always refused, regardless of mode or grants.
    Refused(&'static str),
    /// Safe read-only query: allowed silently in `broker` and `read-only` modes.
    Read,
    /// State-changing operation: asks once, can be granted per session or saved.
    Write { operation: String },
    /// Destructive or privilege-changing operation: asks every time (`Once`/`Deny`).
    Dangerous { operation: String, reason: &'static str },
}

/// A file path referenced by a `gh` flag that must be read inside the sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileArg {
    /// Index in `argv` holding the path (possibly with `prefix` before it).
    pub arg_index: usize,
    /// Prefix in `argv[arg_index]` before the file path (e.g. `"--body-file="`, `"key=@"`, `""`).
    pub prefix: String,
    /// Raw path string as given by the caller.
    pub path: String,
}

/// Parsed view of one `gh` command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parsed {
    pub class: Class,
    pub subcommand: String,
    /// Repo explicitly named by `-R`/`--repo`, `GH_REPO`, or `gh api repos/<o>/<r>/...`.
    pub explicit_repo: Option<String>,
    /// Whether this command targets a repository (so `--repo` should be pinned).
    pub needs_repo: bool,
    /// Whether this command can use the local branch hint (e.g. `pr view`, `pr create`).
    pub needs_branch: bool,
    /// Whether a third positional target (such as a PR number) was already given.
    pub has_target: bool,
    /// Whether `--fill` / `--fill-first` / `--fill-verbose` was passed to `pr create`.
    pub has_fill: bool,
    /// Whether `gh` expects stdin (e.g. `--body-file -`, `--input -`).
    pub reads_stdin: bool,
    /// Local files that must be read inside the sandbox before talking to the broker.
    pub file_args: Vec<FileArg>,
}

const REFUSED: &[(&str, &str)] = &[
    ("auth", "`gh auth` is blocked by the broker to keep tokens out of the sandbox"),
    ("config", "`gh config` is blocked by the broker"),
    ("alias", "`gh alias` is blocked by the broker"),
    ("extension", "`gh extension` is blocked by the broker"),
    ("ext", "`gh extension` is blocked by the broker"),
    ("secret", "`gh secret` is blocked by the broker"),
    ("ssh-key", "`gh ssh-key` is blocked by the broker"),
    ("gpg-key", "`gh gpg-key` is blocked by the broker"),
];

/// Parse and classify `argv` (arguments after `gh`) with optional `GH_REPO`.
pub fn parse(argv: &[String], gh_repo: Option<&str>) -> Parsed {
    let positionals = flags::collect_positionals(argv);
    let top = positionals.first().map(|(_, s)| s.as_str()).unwrap_or("");
    let sub = positionals.get(1).map(|(_, s)| s.as_str()).unwrap_or("");
    let subcommand = if sub.is_empty() { top.to_string() } else { format!("{top} {sub}") };

    let mut flags = flags::scan_flags(argv, top, sub, &positionals, gh_repo);
    if top == "api"
        && let Some((_, endpoint)) = positionals.get(1)
        && let Some(api_repo) = repo_from_api_endpoint(endpoint)
    {
        flags.explicit_repo = Some(api_repo);
    }

    let class = classify_command(top, sub, argv, &positionals);
    let needs_repo = command_needs_repo(top, sub, &positionals);
    let needs_branch = top == "pr" && matches!(sub, "view" | "checks" | "diff" | "status" | "create");
    let has_target = positionals.len() >= 3;

    Parsed {
        class,
        subcommand,
        explicit_repo: flags.explicit_repo,
        needs_repo,
        needs_branch,
        has_target,
        has_fill: flags.has_fill,
        reads_stdin: flags.reads_stdin,
        file_args: flags.file_args,
    }
}

fn classify_command(top: &str, sub: &str, argv: &[String], positionals: &[(usize, String)]) -> Class {
    if argv.is_empty()
        || matches!(top, "" | "help")
        || argv.iter().any(|a| matches!(a.as_str(), "--help" | "-h" | "--version" | "-v"))
    {
        return Class::Read;
    }
    if let Some((_, why)) = REFUSED.iter().find(|(name, _)| *name == top) {
        return Class::Refused(why);
    }
    match top {
        "status" | "search" => Class::Read,
        "api" => api::classify_api(argv, positionals),
        "issue" => match sub {
            "view" | "list" | "status" => Class::Read,
            "delete" | "transfer" => {
                Class::Dangerous { operation: format!("gh:issue_{sub}"), reason: "destructive issue operation" }
            }
            _ => Class::Write { operation: format!("gh:issue_{}", non_empty(sub)) },
        },
        "pr" => match sub {
            "view" | "list" | "status" | "checks" | "diff" => Class::Read,
            "merge" if argv.iter().any(|a| a == "--admin") => Class::Dangerous {
                operation: "gh:pr_merge_admin".into(),
                reason: "merging PR with --admin bypasses branch protection",
            },
            _ => Class::Write { operation: format!("gh:pr_{}", non_empty(sub)) },
        },
        "run" => match sub {
            "view" | "list" | "watch" => Class::Read,
            "delete" => Class::Dangerous { operation: "gh:run_delete".into(), reason: "deletes a workflow run" },
            _ => Class::Write { operation: format!("gh:run_{}", non_empty(sub)) },
        },
        "workflow" => match sub {
            "view" | "list" => Class::Read,
            _ => Class::Write { operation: format!("gh:workflow_{}", non_empty(sub)) },
        },
        "release" => match sub {
            "view" | "list" => Class::Read,
            "delete" | "delete-asset" => {
                Class::Dangerous { operation: format!("gh:release_{sub}"), reason: "deletes a release or asset" }
            }
            _ => Class::Write { operation: format!("gh:release_{}", non_empty(sub)) },
        },
        "repo" => match sub {
            "view" | "list" => Class::Read,
            "delete" | "archive" | "unarchive" | "rename" | "edit" | "deploy-key" => Class::Dangerous {
                operation: format!("gh:repo_{sub}"),
                reason: "destructive or administrative repository operation",
            },
            _ => Class::Write { operation: format!("gh:repo_{}", non_empty(sub)) },
        },
        "label" => match sub {
            "list" => Class::Read,
            "delete" => Class::Dangerous { operation: "gh:label_delete".into(), reason: "deletes a label" },
            _ => Class::Write { operation: format!("gh:label_{}", non_empty(sub)) },
        },
        "cache" => match sub {
            "list" => Class::Read,
            "delete" => Class::Dangerous { operation: "gh:cache_delete".into(), reason: "deletes an Actions cache" },
            _ => Class::Write { operation: format!("gh:cache_{}", non_empty(sub)) },
        },
        "project" => match sub {
            "view" | "list" | "item-list" | "field-list" => Class::Read,
            "delete" | "item-delete" => {
                Class::Dangerous { operation: format!("gh:project_{sub}"), reason: "deletes a project or item" }
            }
            _ => Class::Write { operation: format!("gh:project_{}", non_empty(sub)) },
        },
        "ruleset" => match sub {
            "view" | "list" | "check" => Class::Read,
            _ => Class::Write { operation: format!("gh:ruleset_{}", non_empty(sub)) },
        },
        "gist" => match sub {
            "view" | "list" => Class::Read,
            "delete" => Class::Dangerous { operation: "gh:gist_delete".into(), reason: "deletes a gist" },
            _ => Class::Write { operation: format!("gh:gist_{}", non_empty(sub)) },
        },
        "attestation" if sub == "verify" => Class::Read,
        _ => Class::Write { operation: format!("gh:{top}") },
    }
}

fn command_needs_repo(top: &str, sub: &str, positionals: &[(usize, String)]) -> bool {
    match top {
        "issue" | "pr" | "run" | "workflow" | "release" | "label" | "cache" | "ruleset" => true,
        "repo" => sub != "list" && sub != "create",
        "api" => positionals.get(1).is_some_and(|(_, ep)| {
            ep.contains("{owner}") || ep.contains("{repo}") || ep.contains(":owner") || ep.contains(":repo")
        }),
        _ => false,
    }
}

/// Normalize `owner/repo` or `github.com/owner/repo` into `owner/repo`.
pub fn normalize_repo(raw: &str) -> Option<String> {
    let s = raw.trim().trim_end_matches(".git").trim_end_matches('/');
    let s = s
        .strip_prefix("https://github.com/")
        .or_else(|| s.strip_prefix("http://github.com/"))
        .or_else(|| s.strip_prefix("github.com/"))
        .or_else(|| s.strip_prefix("git@github.com:"))
        .unwrap_or(s);
    valid_repo(s).then(|| s.to_string())
}

/// Extract `owner/repo` from a REST endpoint like `repos/owner/repo/issues`.
pub fn repo_from_api_endpoint(endpoint: &str) -> Option<String> {
    let rest = endpoint.trim_start_matches('/').strip_prefix("repos/")?;
    let mut parts = rest.split('/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    if owner.starts_with('{') || owner.starts_with(':') || repo.starts_with('{') || repo.starts_with(':') {
        return None;
    }
    let slug = format!("{owner}/{repo}");
    valid_repo(&slug).then_some(slug)
}

fn non_empty(sub: &str) -> &str {
    if sub.is_empty() { "unknown" } else { sub }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| (*a).to_string()).collect()
    }

    #[test]
    fn classifies_reads_writes_dangerous_and_refused() {
        assert_eq!(parse(&s(&["issue", "view", "496"]), None).class, Class::Read);
        assert_eq!(parse(&s(&["run", "view", "123", "--log-failed"]), None).class, Class::Read);
        assert_eq!(parse(&s(&["pr", "checks", "42"]), None).class, Class::Read);
        assert!(matches!(parse(&s(&["auth", "token"]), None).class, Class::Refused(_)));
        assert!(matches!(parse(&s(&["secret", "list"]), None).class, Class::Refused(_)));
        assert!(matches!(parse(&s(&["ssh-key", "list"]), None).class, Class::Refused(_)));
        assert!(matches!(parse(&s(&["pr", "create", "--title", "x"]), None).class, Class::Write { .. }));
        assert!(matches!(parse(&s(&["issue", "create", "--title", "x"]), None).class, Class::Write { .. }));
        assert!(matches!(parse(&s(&["repo", "delete", "o/r"]), None).class, Class::Dangerous { .. }));
        assert!(matches!(parse(&s(&["pr", "merge", "1", "--admin"]), None).class, Class::Dangerous { .. }));
        assert!(matches!(parse(&s(&["unknown-subcmd"]), None).class, Class::Write { .. }));
    }

    #[test]
    fn classifies_gh_api_methods_and_graphql() {
        assert_eq!(parse(&s(&["api", "repos/o/r/issues"]), None).class, Class::Read);
        assert_eq!(parse(&s(&["api", "repos/o/r/issues"]), None).explicit_repo.as_deref(), Some("o/r"));
        assert!(matches!(parse(&s(&["api", "repos/o/r/issues", "-f", "title=hi"]), None).class, Class::Write { .. }));
        assert!(matches!(
            parse(&s(&["api", "-X", "DELETE", "repos/o/r/issues/1"]), None).class,
            Class::Dangerous { .. }
        ));
        assert_eq!(parse(&s(&["api", "graphql", "-f", "query=query { viewer { login } }"]), None).class, Class::Read);
        assert!(matches!(
            parse(&s(&["api", "graphql", "-f", "query=mutation { closeIssue(input:{}) { clientMutationId } }"]), None)
                .class,
            Class::Write { .. }
        ));
    }

    #[test]
    fn extracts_file_reading_flags() {
        let p = parse(&s(&["issue", "create", "--title", "t", "--body-file", "/etc/passwd"]), None);
        assert_eq!(p.file_args, vec![FileArg { arg_index: 5, prefix: String::new(), path: "/etc/passwd".into() }]);
        let p = parse(&s(&["api", "repos/o/r/issues", "-F", "body=@note.md"]), None);
        assert_eq!(p.file_args, vec![FileArg { arg_index: 3, prefix: "body=@".into(), path: "note.md".into() }]);
        let p = parse(&s(&["issue", "create", "--body-file", "-"]), None);
        assert!(p.file_args.is_empty() && p.reads_stdin);
    }
}
