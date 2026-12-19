//! The workspace row above the status line: the session's cwd and git branch,
//! read from `.git/HEAD` without a git process and refreshed after a checkout.

use crate::common::*;
use construct_dev::drive;
use serde_json::json;
use std::process::Command;

fn play(d: &mut drive::Driver, script: &str) {
    let mut log = vec![];
    if let Err(e) = drive::run_script(d, script, &mut log) {
        panic!("{e:#}\n{}", String::from_utf8_lossy(&log));
    }
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "init.defaultBranch=main"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn workspace_row_shows_the_cwd_and_branch_and_refreshes_it() {
    let env = Env::new("workspace-row", json!({ "steps": [ { "text": "noted" } ] }));
    env.config("[learn]\nenabled = false\n");
    git(&env.work, &["init", "-q"]);
    git(&env.work, &["checkout", "-q", "-b", "feat/row"]);
    std::fs::write(env.work.join("a.txt"), "hello\n").unwrap();
    git(&env.work, &["add", "a.txt"]);
    git(&env.work, &["commit", "-q", "-m", "initial"]);

    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        100,
        30,
    )
    .unwrap();
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {w}\nwait \"feat/row\" {w}\nexpect-style \"▸\" fg=#bb9af7\nexpect-style \"feat/row\" fg=#7dcfff\n",
            w = budget(5000)
        ),
    );
    let screen = d.text();
    let row = screen.lines().find(|l| l.contains("▸ ")).expect("workspace row");
    assert!(row.contains("work"), "cwd missing from workspace row: {row}");
    assert!(row.contains("⎇ feat/row"), "branch missing from workspace row: {row}");
    assert!(screen.contains("openrouter/free"), "status line missing:\n{screen}");

    // A checkout in another shell shows after the one-second refresh on a
    // later drawn frame (here typing a key forces the frame).
    std::fs::write(env.work.join(".git/HEAD"), "ref: refs/heads/feat/moved\n").unwrap();
    play(&mut d, &format!("sleep 1100\ntype x\nwait \"feat/moved\" {w}\nexpect \"⎇ feat/moved\"\n", w = budget(5000)));
    let row = d.text().lines().find(|l| l.contains("▸ ")).unwrap().to_string();
    assert!(row.contains("⎇ feat/moved"), "branch did not refresh: {row}");
    d.kill();
}
