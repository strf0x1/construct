//! Shell command segmentation, command-substitution scanning, and entropy
//! heuristics for `permission::risk` (#451).

/// One pipeline or compound-command segment produced by [`split_segments`].
pub(super) struct Segment {
    pub(super) tokens: Vec<String>,
    pub(super) piped_to_next: bool,
    pub(super) has_output_redirect: bool,
}

const NETWORK_OR_MUTATE_VERBS: &[&str] = &["curl", "wget", "rm", "chmod", "chown", "sh", "bash", "eval"];
const SAFE_SOLO: &[&str] = &[
    "ls", "cat", "head", "tail", "wc", "pwd", "echo", "printf", "which", "true", "false", "rg", "grep", "egrep",
    "fgrep", "stat", "file", "diff", "sort", "uniq", "cut", "tr", "uname", "date", "dirname", "basename", "realpath",
    "pytest", "env", "printenv", "tree", "jq",
];
const SAFE_GIT_SUBS: &[&str] = &["status", "diff", "log", "show", "branch", "rev-parse", "ls-files", "describe", "tag"];
const SAFE_CARGO_SUBS: &[&str] = &["test", "check", "build", "clippy", "fmt", "metadata", "tree", "doc", "bench"];

pub(super) fn is_bucket_safe(cmd: &str, args: &[String]) -> bool {
    if SAFE_SOLO.contains(&cmd) {
        return true;
    }
    if cmd == "git" {
        return git_subcommand(args).is_some_and(|sub| {
            SAFE_GIT_SUBS.contains(&sub) && !(sub == "branch" && args.iter().any(|a| a == "-d" || a == "-D"))
        });
    }
    if cmd == "cargo" {
        return args.first().is_some_and(|sub| SAFE_CARGO_SUBS.contains(&sub.as_str()));
    }
    if matches!(cmd, "npm" | "pnpm" | "yarn" | "bun" | "go") {
        return args.first().is_some_and(|sub| matches!(sub.as_str(), "test" | "vet" | "version" | "--version"));
    }
    if cmd == "find" {
        return !args.iter().any(|a| matches!(a.as_str(), "-exec" | "-execdir" | "-delete"));
    }
    false
}

pub(super) fn git_subcommand(args: &[String]) -> Option<&str> {
    let mut skip = false;
    for a in args {
        if std::mem::take(&mut skip) {
            continue;
        }
        if matches!(a.as_str(), "-C" | "-c" | "--git-dir" | "--work-tree") {
            skip = true;
            continue;
        }
        if a.starts_with('-') {
            continue;
        }
        return Some(a.as_str());
    }
    None
}

pub(super) fn cmd_basename(raw: &str) -> &str {
    raw.rsplit('/').next().unwrap_or(raw)
}

pub(super) fn base_cmd(tokens: &[String]) -> &str {
    strip_env_assignments(tokens).first().map(|s| cmd_basename(s)).unwrap_or("")
}

pub(super) fn strip_env_assignments(tokens: &[String]) -> &[String] {
    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        if let Some((k, _)) = t.split_once('=')
            && !k.is_empty()
            && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            i += 1;
            continue;
        }
        break;
    }
    &tokens[i..]
}

pub(super) fn has_risky_command_substitution(cmd: &str) -> bool {
    let mut rest = cmd;
    while let Some(pos) = rest.find("$(") {
        let inner = rest.get(pos + 2..).unwrap_or("");
        let mut depth = 1usize;
        let mut end = inner.len();
        for (idx, b) in inner.bytes().enumerate() {
            if b == b'(' {
                depth += 1;
            } else if b == b')' {
                depth -= 1;
                if depth == 0 {
                    end = idx;
                    break;
                }
            }
        }
        let body = inner.get(..end).unwrap_or("");
        if body.contains("$(")
            || body
                .split(|c: char| c.is_whitespace() || ";|&".contains(c))
                .any(|w| NETWORK_OR_MUTATE_VERBS.contains(&cmd_basename(w)))
        {
            return true;
        }
        rest = inner.get(end..).unwrap_or("");
    }
    false
}

/// Detect obfuscated high-entropy blobs (>= 40 chars, entropy >= 4.5 bits/char),
/// skipping git SHAs, UUIDs, URLs, and file paths.
pub(super) fn is_high_entropy_blob(token: &str) -> bool {
    if token.len() < 40 || token.contains('/') || token.contains("://") || token.contains(' ') {
        return false;
    }
    if token.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
        return false;
    }
    let mut counts = [0u32; 256];
    for &b in token.as_bytes() {
        counts[b as usize] += 1;
    }
    let len = token.len() as f64;
    let entropy: f64 = counts
        .iter()
        .filter(|&&c| c > 0)
        .map(|&c| {
            let p = c as f64 / len;
            -p * p.log2()
        })
        .sum();
    entropy >= 4.5
}

/// Split a shell command into segments separated by `;`, `&&`, `||`, `|`, and `\n`.
pub(super) fn split_segments(command: &str) -> Vec<Segment> {
    let mut out = Vec::new();
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut has_redirect = false;
    let mut chars = command.chars().peekable();

    let flush_tok = |cur: &mut String, tokens: &mut Vec<String>| {
        if !cur.is_empty() {
            tokens.push(std::mem::take(cur));
        }
    };

    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                for ch in chars.by_ref() {
                    if ch == '\'' {
                        break;
                    }
                    cur.push(ch);
                }
            }
            '"' => {
                while let Some(ch) = chars.next() {
                    if ch == '"' {
                        break;
                    }
                    if ch == '\\' {
                        cur.extend(chars.next());
                    } else {
                        cur.push(ch);
                    }
                }
            }
            '\\' => cur.extend(chars.next()),
            '>' => {
                flush_tok(&mut cur, &mut tokens);
                let is_stderr_null = tokens.last().is_some_and(|t| t == "2")
                    && (chars.peek() == Some(&'&')
                        || chars.clone().take(9).collect::<String>().starts_with("/dev/null"));
                if !is_stderr_null {
                    has_redirect = true;
                }
                if chars.peek() == Some(&'>') || chars.peek() == Some(&'&') {
                    chars.next();
                }
            }
            '|' => {
                flush_tok(&mut cur, &mut tokens);
                let is_or = chars.peek() == Some(&'|');
                if is_or {
                    chars.next();
                }
                out.push(Segment {
                    tokens: std::mem::take(&mut tokens),
                    piped_to_next: !is_or,
                    has_output_redirect: std::mem::take(&mut has_redirect),
                });
            }
            ';' | '\n' => {
                flush_tok(&mut cur, &mut tokens);
                out.push(Segment {
                    tokens: std::mem::take(&mut tokens),
                    piped_to_next: false,
                    has_output_redirect: std::mem::take(&mut has_redirect),
                });
            }
            '&' => {
                flush_tok(&mut cur, &mut tokens);
                if chars.peek() == Some(&'&') {
                    chars.next();
                }
                out.push(Segment {
                    tokens: std::mem::take(&mut tokens),
                    piped_to_next: false,
                    has_output_redirect: std::mem::take(&mut has_redirect),
                });
            }
            c if c.is_whitespace() => flush_tok(&mut cur, &mut tokens),
            c => cur.push(c),
        }
    }
    flush_tok(&mut cur, &mut tokens);
    if !tokens.is_empty() {
        out.push(Segment { tokens, piped_to_next: false, has_output_redirect: has_redirect });
    }
    out
}
