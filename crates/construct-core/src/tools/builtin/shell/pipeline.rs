//! Pipeline-stage failures the shell's exit code hides (#262).
//!
//! A pipeline's exit status is its last stage's, so `pytest ... | tail -5`
//! reports success when the tests fail. The wrapper captures `PIPESTATUS`
//! (bash only; `sh` has none) into a file under `$TMPDIR` and the caller
//! appends a note naming the failed earlier stages. The ok/err outcome is
//! untouched: the note is transparency, not a stricter exit rule. No
//! `pipefail`: `grep | head` would start failing on SIGPIPE (141) and on
//! grep's no-match (1), so both are ignored here.
//!
//! Only the last top-level pipeline is covered: `PIPESTATUS` describes
//! nothing older, and pipelines inside subshells, `$(...)` and heredocs are
//! not parsed. A stage-count mismatch between the parsed pipeline and the
//! captured statuses also suppresses the note: never guess.

use crate::sandbox::Policy;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The env var the wrapper writes the captured `PIPESTATUS` to.
pub(super) const CAPTURE_ENV: &str = "CONSTRUCT_PIPELINE_FILE";

/// The sandboxed `shell -c` command for a command, plus the `PIPESTATUS`
/// capture file it writes when `shell` is bash — so a failed stage hidden
/// by a later `| tail` can be named (#262). `/bin/sh` has no `PIPESTATUS`,
/// so it gets no capture file.
pub(super) fn build(
    policy: &Policy,
    shell: &str,
    command: &str,
    env: &[(String, String)],
) -> (tokio::process::Command, Option<PathBuf>) {
    let capture = (shell == "/bin/bash").then(|| capture_file(&policy.tmp));
    let mut cmd = policy.command(shell, &wrap(command, capture.as_deref()));
    if let Some(path) = &capture {
        cmd.env(CAPTURE_ENV, path);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    (cmd, capture)
}

/// The script for a command: the command itself, then capture of its
/// `PIPESTATUS`, then `exit` with the last stage's status (the command's
/// exit code). `$?` is never read: capturing the array first clobbers it.
/// Without a capture file (no bash) the script is the command unchanged.
pub(super) fn wrap(command: &str, capture: Option<&Path>) -> String {
    match capture {
        None => format!("exec 2>&1\n{command}"),
        Some(_) => format!(
            "exec 2>&1\n{command}\n__construct_ps=(\"${{PIPESTATUS[@]}}\")\nprintf '%s\\n' \"${{__construct_ps[*]}}\" > \"${{{CAPTURE_ENV}}}\" 2>/dev/null || true\n__construct_n=${{#__construct_ps[@]}}\nif (( __construct_n == 0 )); then exit 0; fi\nexit \"${{__construct_ps[$((__construct_n - 1))]}}\""
        ),
    }
}

/// A unique capture file under the sandbox's private `$TMPDIR`.
pub(super) fn capture_file(tmp: &Path) -> PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    tmp.join(format!("construct-pipeline-{}-{nanos}", std::process::id()))
}

/// Append the pipeline note to `out` from the capture file, when the command
/// ran to completion. Returns `true` when an earlier pipeline stage failed.
/// The capture file is removed either way.
pub(super) fn annotate(out: &mut String, command: &str, stopped: bool, capture: Option<&Path>) -> bool {
    let Some(path) = capture else { return false };
    let Some(statuses) = read_statuses(path) else { return false };
    if !stopped {
        let n = note(command, &statuses);
        if !n.is_empty() {
            out.push_str(&n);
            return true;
        }
    }
    false
}

/// The captured stage exit codes, or `None` when the capture line never ran
/// (the command `exec`ed or exited itself) or the file is unreadable.
/// The file is removed either way.
pub(super) fn read_statuses(path: &Path) -> Option<Vec<i32>> {
    let text = std::fs::read_to_string(path).ok()?;
    let _ = std::fs::remove_file(path);
    let codes: Result<Vec<i32>, _> = text.split_whitespace().map(str::parse).collect();
    codes.ok().filter(|c| !c.is_empty())
}

/// The note for `command` whose last pipeline exited with `statuses`, or an
/// empty string when no earlier stage failed in a way worth naming.
pub(super) fn note(command: &str, statuses: &[i32]) -> String {
    if statuses.len() < 2 {
        return String::new();
    }
    let Some(stages) = last_pipeline_stages(command) else { return String::new() };
    if stages.len() != statuses.len() {
        return String::new();
    }
    let failed: Vec<String> = statuses[..statuses.len() - 1]
        .iter()
        .enumerate()
        .filter_map(|(i, &code)| {
            let stage = stages[i].as_str();
            if code == 0 || code == 141 || (code == 1 && is_search(stage)) {
                None
            } else {
                Some(format!("stage {} exited {code}", i + 1))
            }
        })
        .collect();
    if failed.is_empty() {
        String::new()
    } else {
        format!("\n[pipeline: {}; the command's status is the last stage's]", failed.join("; "))
    }
}

/// Search tools use exit 1 for "no match", not failure.
fn is_search(stage: &str) -> bool {
    matches!(stage, "grep" | "egrep" | "fgrep" | "rg" | "ag" | "ack")
}

/// The command name of each stage of the last top-level pipeline in
/// `command`, or `None` when the last statement is not a top-level pipeline
/// or contains a heredoc (whose body is not parsed).
fn last_pipeline_stages(command: &str) -> Option<Vec<String>> {
    let b = command.as_bytes();
    let mut stages: Vec<(usize, usize)> = Vec::new();
    let mut last: Option<Vec<(usize, usize)>> = None;
    let mut saw_pipe = false;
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
            b'<' if !single && !double && !backtick && depth == 0 && b.get(i + 1) == Some(&b'<') => return None,
            b'|' if !single && !double && !backtick && depth == 0 => {
                stages.push((start, i));
                start = i + 1;
                saw_pipe = true;
                if b.get(i + 1) == Some(&b'&') {
                    i += 1;
                }
            }
            b';' | b'&' | b'\n' | b'\r' if !single && !double && !backtick && depth == 0 => {
                if saw_pipe {
                    stages.push((start, i));
                    last = Some(std::mem::take(&mut stages));
                } else {
                    stages.clear();
                }
                saw_pipe = false;
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if saw_pipe {
        stages.push((start, b.len()));
        last = Some(stages);
    }
    // Ranges end at ASCII separators (`|`, `;`, …) or the string bounds,
    // so every slice is on a char boundary.
    last.map(|ranges| ranges.iter().filter_map(|&(s, e)| command.get(s..e)).map(stage_command).collect())
}

/// The basename of the command that starts a pipeline stage, skipping
/// `!`, `time`, `sudo`, `command`/`builtin`/`env` and `NAME=value` prefixes.
/// Empty when the stage starts with a subshell, substitution or `$`.
fn stage_command(stage: &str) -> String {
    for token in stage.split_whitespace() {
        let token = token.trim_matches(|ch| matches!(ch, '"' | '\''));
        if matches!(token, "!" | "time" | "sudo" | "command" | "builtin" | "env")
            || token.split_once('=').is_some_and(|(name, _)| {
                !name.is_empty()
                    && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                    && !name.as_bytes()[0].is_ascii_digit()
            })
        {
            continue;
        }
        if token.starts_with('(') || token.starts_with('$') || token.starts_with('`') {
            return String::new();
        }
        return token.rsplit('/').next().unwrap_or("").to_string();
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_first_stage_is_named() {
        assert_eq!(
            note("false | tail -1", &[1, 0]),
            "\n[pipeline: stage 1 exited 1; the command's status is the last stage's]"
        );
        assert_eq!(
            note("pytest -q 2>&1 | tail -5", &[1, 0]),
            "\n[pipeline: stage 1 exited 1; the command's status is the last stage's]"
        );
    }

    #[test]
    fn sigpipe_and_search_no_match_stay_quiet() {
        assert_eq!(note("yes | head -1", &[141, 0]), "");
        assert_eq!(note("printf 'x\\n' | grep -q z | cat", &[0, 1, 0]), "");
        assert_eq!(note("rg -q z f | wc -l", &[1, 0]), "");
        assert_eq!(note("grep foo f | head -1", &[0, 0]), "");
    }

    #[test]
    fn the_last_stage_is_never_named() {
        assert_eq!(note("echo hi | grep -q z", &[0, 1]), "");
        assert_eq!(
            note("false | false", &[1, 1]),
            "\n[pipeline: stage 1 exited 1; the command's status is the last stage's]"
        );
    }

    #[test]
    fn several_failed_stages_are_all_named() {
        assert_eq!(
            note("a | b | c", &[2, 3, 0]),
            "\n[pipeline: stage 1 exited 2; stage 2 exited 3; the command's status is the last stage's]"
        );
        assert_eq!(
            note("false | grep -q x | tail -1", &[1, 1, 0]),
            "\n[pipeline: stage 1 exited 1; the command's status is the last stage's]"
        );
    }

    #[test]
    fn only_the_last_top_level_pipeline_counts() {
        assert_eq!(note("false | tail -1; echo done", &[0]), "");
        assert_eq!(note("false", &[1]), "");
        assert_eq!(note("echo hi", &[0]), "");
        assert_eq!(note("(false | tail -1)", &[0]), "");
    }

    #[test]
    fn a_quoted_pipe_is_not_a_stage_boundary() {
        assert_eq!(note("echo 'a | b' | tail -1", &[0, 0]), "");
        assert_eq!(
            note("echo 'a | b' | tail -1", &[1, 0]),
            "\n[pipeline: stage 1 exited 1; the command's status is the last stage's]"
        );
    }

    #[test]
    fn stage_names_are_basenames_after_prefixes() {
        assert_eq!(note("/usr/bin/grep -q z f | wc -l", &[1, 0]), "");
        assert_eq!(note("FOO=bar sudo grep -q z f | wc -l", &[1, 0]), "");
        assert_eq!(
            note("command false | tail -1", &[1, 0]),
            "\n[pipeline: stage 1 exited 1; the command's status is the last stage's]"
        );
    }

    #[test]
    fn a_status_count_mismatch_suppresses_the_note() {
        assert_eq!(note("false | tail -1", &[1, 0, 0]), "");
        assert_eq!(note("false | tail -1", &[1]), "");
    }

    #[test]
    fn wrap_keeps_the_original_exit_code() {
        let script = wrap("false | tail -1", Some(Path::new("/tmp/capture")));
        assert!(script.contains("exec 2>&1\nfalse | tail -1\n"), "{script}");
        assert!(script.contains("__construct_ps=(\"${PIPESTATUS[@]}\")"), "{script}");
        assert!(script.contains("if (( __construct_n == 0 )); then exit 0; fi"), "{script}");
        assert!(script.contains("exit \"${__construct_ps[$((__construct_n - 1))]}\""), "{script}");
        assert_eq!(wrap("echo hi", None), "exec 2>&1\necho hi");
    }
}
