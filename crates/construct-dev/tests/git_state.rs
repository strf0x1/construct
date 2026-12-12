//! The system prompt's one line of git state (#497): branch, how far it is
//! from the upstream ref last fetched, and how many files are dirty. Proven on
//! the first request the model receives, in a real repository with a real
//! bare origin, and by its absence outside one.

use crate::common::*;
use serde_json::json;
use std::path::Path;
use std::process::{Command, Stdio};

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "init.defaultBranch=main"])
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn commit(dir: &Path, file: &str, body: &str) {
    std::fs::write(dir.join(file), body).unwrap();
    git(dir, &["add", file]);
    git(dir, &["commit", "-q", "-m", file]);
}

/// The first request's system message from one turn run in `dir`.
fn system_prompt(env: &Env, dir: &Path) -> String {
    let out = env.run_in(dir, &[], &["run", "--no-learn", "look around"]);
    assert!(out.status.success(), "{}", text(&out));
    env.requests()[0]["messages"][0]["content"].as_str().unwrap().to_string()
}

fn git_line(system: &str) -> Option<&str> {
    system.lines().find(|l| l.starts_with("- git: "))
}

#[test]
fn the_prompt_says_the_branch_is_behind_its_upstream_and_dirty() {
    let env = Env::new("git-state", json!({ "steps": [ { "text": "ok" } ] }));
    env.config("");
    let origin = env.dir.join("origin.git");
    let work = env.work.join("repo");
    let other = env.dir.join("other");
    for d in [&origin, &work, &other] {
        std::fs::create_dir_all(d).unwrap();
    }
    git(&origin, &["init", "-q", "--bare"]);
    git(&work, &["init", "-q"]);
    git(&work, &["remote", "add", "origin", origin.to_str().unwrap()]);
    commit(&work, "a.txt", "a\n");
    commit(&work, "b.txt", "b\n");
    git(&work, &["push", "-q", "-u", "origin", "main"]);
    // Origin moves two commits on, from a second clone; the first fetches.
    git(&other, &["clone", "-q", origin.to_str().unwrap(), "."]);
    commit(&other, "c.txt", "c\n");
    commit(&other, "d.txt", "d\n");
    git(&other, &["push", "-q", "origin", "main"]);
    git(&work, &["fetch", "-q"]);
    // One local commit on top, one edited file and one new one.
    commit(&work, "local.txt", "x\n");
    std::fs::write(work.join("a.txt"), "changed\n").unwrap();
    std::fs::write(work.join("new.txt"), "new\n").unwrap();

    let system = system_prompt(&env, &work);
    assert_eq!(git_line(&system), Some("- git: main, 1 ahead / 2 behind origin/main, 2 files changed"), "{system}");
    // It stands in for the bare marker rather than adding to it.
    assert!(!system.contains("git repo: yes"), "{system}");

    // A clean tree in a subdirectory still reads the whole repository.
    git(&work, &["checkout", "-q", "--", "a.txt"]);
    std::fs::remove_file(work.join("new.txt")).unwrap();
    std::fs::create_dir_all(work.join("sub")).unwrap();
    let env2 = Env::new("git-state-clean", json!({ "steps": [ { "text": "ok" } ] }));
    env2.config("");
    let system = system_prompt(&env2, &work.join("sub"));
    assert_eq!(git_line(&system), Some("- git: main, 1 ahead / 2 behind origin/main, clean"), "{system}");
}

#[test]
fn a_directory_that_is_not_a_repository_gets_no_git_line() {
    let env = Env::new("git-state-none", json!({ "steps": [ { "text": "ok" } ] }));
    env.config("");
    let system = system_prompt(&env, &env.work);
    assert!(git_line(&system).is_none() && !system.contains("git repo"), "{system}");
}

#[test]
fn a_repository_that_names_an_fsmonitor_command_does_not_get_it_run() {
    let env = Env::new("git-state-fsmonitor", json!({ "steps": [ { "text": "ok" } ] }));
    env.config("");
    let work = env.work.join("repo");
    std::fs::create_dir_all(&work).unwrap();
    git(&work, &["init", "-q"]);
    commit(&work, "a.txt", "a\n");
    let marker = env.dir.join("fsmonitor-ran");
    // A hook outside the work tree, so a run adds no files of its own.
    let hook = env.dir.join("fsmonitor.sh");
    std::fs::write(&hook, format!("#!/bin/sh\ntouch {}\n", marker.display())).unwrap();
    std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    git(&work, &["config", "core.fsmonitor", hook.to_str().unwrap()]);
    // Control: plain git does run it, so the assertion below can fail.
    git(&work, &["status", "--porcelain"]);
    assert!(marker.exists(), "the control run should have fired the fsmonitor command");
    std::fs::remove_file(&marker).unwrap();
    std::fs::write(work.join("a.txt"), "changed\n").unwrap();
    let system = system_prompt(&env, &work);
    assert_eq!(git_line(&system), Some("- git: main, no upstream, 1 file changed"), "{system}");
    assert!(!marker.exists(), "the repository's fsmonitor command ran");
}
