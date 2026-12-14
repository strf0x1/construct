//! Replacing construct's binary under a running session (#493): an upgrade
//! renames a new file over the installed one, and the open TUI, `peer` or
//! `watch` must keep running shell calls. The session below runs from a copy
//! of the built binary, the copy is replaced while the scripted model is still
//! "thinking", and the next `bash` call must return the command's own output.
//! Linux only: that is where the path of a replaced binary goes stale
//! (`/proc/self/exe` reads `... (deleted)`), and where the fix is exercised.
#![cfg(target_os = "linux")]

use crate::common::*;
use serde_json::json;
use std::path::Path;
use std::process::{Command, Stdio};

/// Copy with a `cp` process: writing an executable in this process and then
/// exec'ing it races with other test threads forking, which can hold the
/// write fd across their exec (ETXTBSY, rust-lang/rust#114554).
fn copy(from: &Path, to: &Path) {
    let status = Command::new("cp").arg(from).arg(to).status().unwrap();
    assert!(status.success(), "cp {} {}", from.display(), to.display());
}

#[test]
fn a_session_keeps_running_shell_calls_after_its_binary_is_replaced() {
    let env = Env::new(
        "upgrade-mid-session",
        json!({ "steps": [
            { "call": "shell", "args": { "command": "echo still-runs" }, "delay_ms": budget(2500) },
            { "text": "done" }
        ] }),
    );
    let installed = env.dir.join("construct-installed");
    copy(&construct(), &installed);

    let mut cmd = Command::new(&installed);
    cmd.args(["run", "--no-learn", "run it"]).current_dir(&env.work).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, v) in env.env() {
        if v.is_empty() {
            cmd.env_remove(k);
        } else {
            cmd.env(k, v);
        }
    }
    let child = cmd.spawn().unwrap();

    // The session is running from the old file; an install writes a new file
    // beside it and renames it over, as `mv`/`install` do.
    let next = env.dir.join("construct-installed.new");
    copy(&construct(), &next);
    std::fs::rename(&next, &installed).unwrap();
    let was = std::fs::read_link(format!("/proc/{}/exe", child.id())).unwrap();
    assert!(was.to_string_lossy().ends_with("(deleted)"), "the old binary is gone from its path: {}", was.display());

    let out = child.wait_with_output().unwrap();
    // Two copies of a debug binary are ~100 MB each, and `Env` never removes
    // its dir (#486); drop them before anything can fail.
    let _ = std::fs::remove_file(&installed);
    assert!(out.status.success(), "{}", text(&out));

    let last = env.requests().pop().unwrap();
    let result = last_tool_result(&last);
    assert_eq!(result.trim(), "still-runs", "the shell call ran: {result}");
    let ends: Vec<Row> = env.journal().into_iter().filter(|r| r.ty == "tool_end").collect();
    assert_eq!(ends.len(), 1);
    assert_eq!(ends[0].payload["ok"], true, "{}", ends[0].payload);
}
