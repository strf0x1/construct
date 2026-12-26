//! Classify whether a shell command is pure read-only inspection (file/dir
//! listing, searching, reading, git status/diff/log) rather than a build,
//! test, lint, or verification run. Used by `shell` to mark whether an exit-0
//! command counts as verification for `verify_edits` (#452).
//!
//! Conservative by design: anything unknown returns `false` (treated as
//! potentially verifying) so custom test/check scripts are never falsely
//! dismissed.

/// True when every top-level command in `command` is a pure read-only
/// inspection utility (e.g. `cat`, `ls`, `rg`, `git status`, `git diff`).
/// Empty commands return `true` (nothing verified).
pub(super) fn is_inspection_command(command: &str) -> bool {
    let parts = split_commands(command);
    if parts.is_empty() {
        return true;
    }
    parts.into_iter().all(|part| is_inspection_stage(&part))
}

fn is_inspection_stage(stage: &str) -> bool {
    let tokens = shell_words(stage);
    let mut i = 0;
    while i < tokens.len() {
        let tok = tokens[i].as_str();
        if matches!(tok, "!" | "time" | "command" | "builtin" | "env") || is_env_assign(tok) {
            i += 1;
            continue;
        }
        break;
    }
    let Some(raw_cmd) = tokens.get(i) else {
        return true;
    };
    if raw_cmd.starts_with('(') || raw_cmd.starts_with('$') || raw_cmd.starts_with('`') {
        return false;
    }
    let cmd = raw_cmd.rsplit('/').next().unwrap_or(raw_cmd);
    let rest = tokens.get(i + 1..).unwrap_or(&[]);
    if cmd == "git" {
        return is_readonly_git(rest);
    }
    matches!(
        cmd,
        "cat"
            | "head"
            | "tail"
            | "less"
            | "more"
            | "bat"
            | "ls"
            | "ll"
            | "dir"
            | "tree"
            | "pwd"
            | "wc"
            | "stat"
            | "file"
            | "realpath"
            | "readlink"
            | "dirname"
            | "basename"
            | "which"
            | "type"
            | "echo"
            | "printf"
            | "true"
            | "nl"
            | "sed"
            | "awk"
            | "cut"
            | "sort"
            | "uniq"
            | "tr"
            | "grep"
            | "egrep"
            | "fgrep"
            | "rg"
            | "ag"
            | "ack"
            | "fd"
            | "find"
            | "diff"
            | "cmp"
            | "comm"
            | "xxd"
            | "hexdump"
            | "od"
            | "strings"
            | "jq"
            | "yq"
    )
}

fn is_readonly_git(args: &[String]) -> bool {
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if matches!(a, "-C" | "-c" | "--git-dir" | "--work-tree") {
            i += 2;
            continue;
        }
        if a.starts_with('-') {
            i += 1;
            continue;
        }
        return matches!(
            a,
            "status"
                | "diff"
                | "log"
                | "show"
                | "branch"
                | "rev-parse"
                | "ls-files"
                | "ls-tree"
                | "blame"
                | "grep"
                | "describe"
                | "shortlog"
                | "remote"
                | "cat-file"
        );
    }
    true
}

fn is_env_assign(token: &str) -> bool {
    token.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            && !name.as_bytes()[0].is_ascii_digit()
    })
}

/// Split `command` into top-level command segments on `|`, `||`, `&&`, `;`, `&`,
/// and newlines, respecting quotes, escapes, and nested parentheses.
fn split_commands(command: &str) -> Vec<String> {
    let b = command.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let (mut single, mut double, mut backtick, mut escaped, mut depth) = (false, false, false, false, 0usize);
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        match c {
            b'\\' if !single => escaped = true,
            b'\'' if !double && !backtick => single = !single,
            b'"' if !single && !backtick => double = !double,
            b'`' if !single && !double => backtick = !backtick,
            b'(' if !single && !double && !backtick => depth += 1,
            b')' if !single && !double && !backtick && depth > 0 => depth -= 1,
            b'|' | b';' | b'&' | b'\n' | b'\r' if !single && !double && !backtick && depth == 0 => {
                if let Some(seg) = command.get(start..i).map(str::trim).filter(|s| !s.is_empty()) {
                    out.push(seg.to_string());
                }
                if (matches!(c, b'|' | b'&') && b.get(i + 1) == Some(&c)) || (c == b'|' && b.get(i + 1) == Some(&b'&'))
                {
                    i += 1;
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if let Some(seg) = command.get(start..).map(str::trim).filter(|s| !s.is_empty()) {
        out.push(seg.to_string());
    }
    out
}

/// Simple quote-aware whitespace tokenizer for a single command segment.
fn shell_words(s: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let (mut single, mut double, mut escaped) = (false, false, false);
    for ch in s.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' if !single => escaped = true,
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            c if c.is_whitespace() && !single && !double => {
                if !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_pure_inspection_and_git_read_commands() {
        for cmd in [
            "git status",
            "git -C sub diff --stat",
            "git log -n 5 && git status",
            "cat src/lib.rs | head -n 40",
            "rg 'foo' crates/ | wc -l",
            "ls -la; pwd",
            "FOO=1 sed -n '1,20p' src/main.rs",
        ] {
            assert!(is_inspection_command(cmd), "should be pure inspection: {cmd}");
        }
    }

    #[test]
    fn treats_builds_tests_and_compound_checks_as_verifying() {
        for cmd in [
            "cargo test",
            "cargo xtask check --quick",
            "cargo test | tail -20",
            "git status && cargo check",
            "pytest tests/",
            "./check.sh",
            "python3 -m unittest discover -s bench",
            "make check",
        ] {
            assert!(!is_inspection_command(cmd), "should count as verification: {cmd}");
        }
    }
}
