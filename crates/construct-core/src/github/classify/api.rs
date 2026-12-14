//! `gh api` method and GraphQL operation classification (#496).
//!
//! The design choice: `gh api` defaults to POST once any field flag (`-f`, `-F`,
//! `--raw-field`, `--field`, `--input`) is present, except read-only GraphQL
//! queries (`gh api graphql -f query=...` with no `mutation` keyword).

use super::Class;

/// Classify a `gh api` invocation by HTTP method, GraphQL operation, and endpoint risk.
pub(super) fn classify_api(argv: &[String], positionals: &[(usize, String)]) -> Class {
    let endpoint = positionals.get(1).map(|(_, s)| s.as_str()).unwrap_or("");
    let mut method: Option<String> = None;
    let mut has_fields = false;
    let mut graphql_query: Option<String> = None;

    let mut i = 0;
    while i < argv.len() {
        let a = argv[i].as_str();
        if a == "-X" || a == "--method" {
            if let Some(m) = argv.get(i + 1) {
                method = Some(m.to_ascii_uppercase());
                i += 2;
                continue;
            }
        } else if let Some(m) = a.strip_prefix("--method=").or_else(|| a.strip_prefix("-X=")) {
            method = Some(m.to_ascii_uppercase());
        } else if matches!(a, "-f" | "-F" | "--raw-field" | "--field" | "--input") {
            has_fields = true;
            if let Some(val) = argv.get(i + 1) {
                if let Some(q) = val.strip_prefix("query=") {
                    graphql_query = Some(q.to_string());
                }
                i += 2;
                continue;
            }
        } else if let Some(val) = a
            .strip_prefix("--raw-field=")
            .or_else(|| a.strip_prefix("--field="))
            .or_else(|| a.strip_prefix("-f="))
            .or_else(|| a.strip_prefix("-F="))
            .or_else(|| a.strip_prefix("--input="))
        {
            has_fields = true;
            if let Some(q) = val.strip_prefix("query=") {
                graphql_query = Some(q.to_string());
            }
        }
        i += 1;
    }

    let effective = method.as_deref().unwrap_or(if has_fields { "POST" } else { "GET" });
    let trimmed = endpoint.trim_start_matches('/');
    if trimmed == "graphql" {
        if effective == "POST"
            && let Some(q) = graphql_query.as_deref()
            && !graphql_is_mutation(q)
        {
            return Class::Read;
        }
        return Class::Write { operation: "gh:api_graphql_mutation".into() };
    }
    if matches!(effective, "GET" | "HEAD") {
        return Class::Read;
    }
    if effective == "DELETE" {
        return Class::Dangerous { operation: "gh:api_delete".into(), reason: "DELETE request via gh api" };
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("/secrets")
        || lower.contains("/keys")
        || lower.contains("/hooks")
        || lower.contains("/collaborators")
        || lower.contains("/protection")
        || lower.ends_with("/transfer")
    {
        return Class::Dangerous { operation: "gh:api_admin".into(), reason: "administrative GitHub API mutation" };
    }
    Class::Write { operation: format!("gh:api_{}", effective.to_ascii_lowercase()) }
}

/// Conservative check for a GraphQL mutation: returns `true` whenever a
/// `mutation` keyword appears outside comments or quoted strings, or when the
/// query is empty / file-backed (`@file`).
fn graphql_is_mutation(query: &str) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() || trimmed.starts_with('@') {
        return true;
    }
    let mut in_string = false;
    let mut escaped = false;
    let mut in_comment = false;
    let mut word = String::new();
    for ch in trimmed.chars() {
        if in_comment {
            if ch == '\n' {
                in_comment = false;
            }
            continue;
        }
        if in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '#' => {
                if word == "mutation" {
                    return true;
                }
                word.clear();
                in_comment = true;
            }
            '"' => {
                if word == "mutation" {
                    return true;
                }
                word.clear();
                in_string = true;
            }
            c if c.is_ascii_alphanumeric() || c == '_' => word.push(c),
            _ => {
                if word == "mutation" {
                    return true;
                }
                word.clear();
            }
        }
    }
    word == "mutation"
}
