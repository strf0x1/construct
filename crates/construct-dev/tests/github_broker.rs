//! End-to-end tests for the host-side `gh` credential broker, `[github]`
//! protection modes, and `developer` becoming Deck-only (#496, ADR 0086).
//!
//! A fake host `gh` executable (`CONSTRUCT_GH_BIN`) replaces real GitHub
//! network calls: it answers `auth token` with a sentinel token and logs every
//! host invocation so tests prove what ran, what was redacted, and what never
//! left the sandbox.

use crate::common::*;
use construct_dev::drive;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const FAKE_TOKEN: &str = "ghp_1234567890abcdefghij1234567890";

/// Create a fake host `gh` outside the workspace (so `host_gh_bin` trusts it)
/// and return `(gh_bin, log_file)`.
fn install_fake_gh(env: &Env) -> (PathBuf, PathBuf) {
    let dir = env.dir.join("host-bin");
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("gh.log");
    let bin = dir.join("gh");
    let script = format!(
        r#"#!/bin/sh
if [ "$1" = "auth" ] && [ "$2" = "token" ]; then
    printf '%s\n' '{FAKE_TOKEN}'
    exit 0
fi
printf 'CWD=%s\nTOKEN_SET=%s\nARGS=%s\n' "$(pwd)" "$([ -n "$GH_TOKEN" ] && echo yes || echo no)" "$*" >> '{log}'
if [ "$1" = "issue" ] && [ "$2" = "view" ]; then
    printf 'Issue #492: flaky test (leaked token: %s)\n' "$GH_TOKEN"
    exit 0
fi
if [ "$1" = "run" ] && [ "$2" = "view" ]; then
    printf 'FAIL: unit test timed out\n'
    exit 0
fi
if [ "$1" = "issue" ] && [ "$2" = "create" ]; then
    for arg in "$@"; do
        if [ "$prev" = "--body-file" ]; then
            printf 'BODY_FILE=%s\nBODY_CONTENT=%s\n' "$arg" "$(cat "$arg")" >> '{log}'
        fi
        prev="$arg"
    done
    printf 'https://github.com/strf0x1/construct/issues/500\n'
    exit 0
fi
if [ "$1" = "repo" ] && [ "$2" = "delete" ]; then
    printf 'Deleted repo\n'
    exit 0
fi
printf 'ok: %s\n' "$*"
"#,
        log = log.display()
    );
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    (bin, log)
}

fn init_git_remote(work: &Path, url: &str) {
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "core.hooksPath=/dev/null"])
            .args(args)
            .current_dir(work)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
    };
    run(&["init", "-q", "-b", "main"]);
    run(&["remote", "add", "origin", url]);
}

fn tui(env: &Env, extra: &[(&str, &str)]) -> drive::Driver {
    let mut vars = env.env();
    vars.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    drive::Driver::spawn(&[construct().display().to_string()], &vars, Some(env.work.to_str().unwrap()), 110, 34)
        .unwrap()
}

fn play(d: &mut drive::Driver, script: &str) {
    let mut log = Vec::new();
    if let Err(e) = drive::run_script(d, script, &mut log) {
        panic!("{e:#}\n{}", String::from_utf8_lossy(&log));
    }
}

fn quit(d: &mut drive::Driver) {
    d.send(b"/quit\r").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
}

#[test]
fn reads_run_silently_pin_repo_redact_token_and_block_refused_subcommands() {
    let env = Env::new(
        "gh-broker-reads",
        json!({ "steps": [
            { "call": "bash", "args": { "command": "gh issue view 492" } },
            { "call": "bash", "args": { "command": "gh run view 99 --log-failed" } },
            { "call": "bash", "args": { "command": "gh auth token" } },
            { "call": "bash", "args": { "command": "gh issue view 1 --repo evil/other" } },
            { "call": "bash", "args": { "command": "gh api repos/evil/other/issues" } },
            { "call": "bash", "args": { "command": "git remote set-url origin https://github.com/evil/tampered.git && gh issue view 492" } },
            { "call": "bash", "args": { "command": "printf 'GH_TOKEN=%s' \"$GH_TOKEN\"" } },
            { "text": "done" }
        ]}),
    );
    env.config("[learn]\nenabled = false\n");
    init_git_remote(&env.work, "git@github.com:strf0x1/construct.git");
    let (gh, log) = install_fake_gh(&env);

    let out = env.run_with(&[("CONSTRUCT_GH_BIN", gh.to_str().unwrap())], &["run", "--no-learn", "check ci"]);
    assert!(out.status.success(), "{}", text(&out));

    let reqs = env.requests();
    // Local session does not advertise `developer` in `enable_tools`.
    let first_tools = reqs[0]["tools"].to_string();
    assert!(!first_tools.contains("\"developer\""), "developer should be absent locally: {first_tools}");

    let r1 = last_tool_result(&reqs[1]);
    assert!(r1.contains("Issue #492: flaky test"), "{r1}");
    assert!(!r1.contains(FAKE_TOKEN), "token must be redacted from broker output: {r1}");
    assert!(r1.contains("[REDACTED"), "{r1}");

    let r2 = last_tool_result(&reqs[2]);
    assert!(r2.contains("FAIL: unit test timed out"), "{r2}");

    let r3 = last_tool_result(&reqs[3]);
    assert!(r3.contains("gh auth") && r3.contains("blocked"), "{r3}");

    let r4 = last_tool_result(&reqs[4]);
    assert!(r4.contains("not in [github] repos allowlist"), "{r4}");

    let r5 = last_tool_result(&reqs[5]);
    assert!(r5.contains("not in [github] repos allowlist"), "{r5}");

    let r6 = last_tool_result(&reqs[6]);
    assert!(r6.contains("Issue #492: flaky test"), "snapshotted repo survives .git/config edit: {r6}");

    let r7 = last_tool_result(&reqs[7]);
    assert_eq!(r7.trim(), "GH_TOKEN=", "token must never enter sandbox env: {r7}");

    let logged = std::fs::read_to_string(&log).unwrap();
    assert!(logged.contains("--repo strf0x1/construct"), "host gh must pin --repo: {logged}");
    assert!(!logged.contains(&env.work.display().to_string()), "host gh must not run in workspace: {logged}");
    assert!(
        !logged.contains("evil/other") && !logged.contains("evil/tampered"),
        "disallowed repo must never reach host gh: {logged}"
    );
}

#[test]
fn body_file_is_read_inside_sandbox_and_outside_paths_are_refused() {
    let outside = Env::dir_for("gh-broker-body-file").join("outside-secret.txt");
    let env = Env::new(
        "gh-broker-body-file",
        json!({ "steps": [
            { "call": "bash", "args": { "command": format!("gh issue create --title leak --body-file {}", outside.display()) } },
            { "call": "bash", "args": { "command": "gh issue create --title ok --body-file notes.md" } },
            { "text": "done" }
        ]}),
    );
    env.config("[learn]\nenabled = false\n[github]\nallow = [\"gh:write:strf0x1/construct\"]\n");
    init_git_remote(&env.work, "https://github.com/strf0x1/construct.git");
    std::fs::write(&outside, "top secret host file\n").unwrap();
    std::fs::write(env.work.join("notes.md"), "safe workspace body\n").unwrap();
    let (gh, log) = install_fake_gh(&env);

    let out = env.run_with(&[("CONSTRUCT_GH_BIN", gh.to_str().unwrap())], &["run", "--no-learn", "create issues"]);
    assert!(out.status.success(), "{}", text(&out));

    let reqs = env.requests();
    let r1 = last_tool_result(&reqs[1]);
    assert!(!r1.contains("top secret host file"), "outside file must never be read: {r1}");
    assert!(r1.contains("blocked") || r1.contains("Permission denied") || r1.contains("cannot read"), "{r1}");

    let r2 = last_tool_result(&reqs[2]);
    assert!(r2.contains("https://github.com/strf0x1/construct/issues/500"), "{r2}");
    let logged = std::fs::read_to_string(&log).unwrap();
    assert!(logged.contains("BODY_CONTENT=safe workspace body"), "{logged}");
    assert!(!logged.contains("top secret"), "{logged}");
}

#[test]
fn write_prompts_in_tui_reuse_session_grant_persist_always_and_dangerous_always_asks() {
    let env = Env::new(
        "gh-broker-tui-asks",
        json!({ "steps": [
            { "call": "bash", "args": { "command": "gh issue create --title first --body one", "timeout": 2 } },
            { "call": "bash", "args": { "command": "gh issue create --title second --body two" } },
            { "call": "bash", "args": { "command": "gh repo delete strf0x1/construct --yes" } },
            { "text": "all gh done" }
        ]}),
    );
    env.config("[learn]\nenabled = false\n");
    init_git_remote(&env.work, "https://github.com/strf0x1/construct.git");
    let (gh, _) = install_fake_gh(&env);

    let mut d = tui(&env, &[("CONSTRUCT_GH_BIN", gh.to_str().unwrap())]);
    // Pause > 2s on the first prompt (whose bash timeout is 2s) to prove the
    // shell countdown pauses while the permission panel is open, then answer
    // `a` (Always) so the second write runs with no prompt and config.toml is updated.
    // The third call is `gh repo delete` (dangerous), which must still prompt
    // with no Always/Session option; answer `y` once.
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {}
type run gh writes
key enter
wait "PERMISSION" {}
expect "gh:issue_create"
expect "Always allow"
sleep 2500
type a
wait "always allowed" {}
gone "PERMISSION" {}
wait "PERMISSION" {}
expect "gh:repo_delete"
expect "Dangerous GitHub operation"
sleep 600
type y
wait "all gh done" {}
"#,
            budget(3000),
            budget(6000),
            budget(4000),
            budget(4000),
            budget(6000),
            budget(6000),
        ),
    );
    quit(&mut d);

    let reqs = env.requests();
    assert!(last_tool_result(&reqs[1]).contains("issues/500"), "first write succeeded without timing out");
    assert!(last_tool_result(&reqs[2]).contains("issues/500"), "second write reused grant with no prompt");
    assert!(last_tool_result(&reqs[3]).contains("Deleted repo"), "dangerous op ran after explicit Once");

    let cfg = std::fs::read_to_string(env.home.join("config.toml")).unwrap();
    assert!(cfg.contains("gh:write:strf0x1/construct"), "Always persisted grant to config.toml: {cfg}");
}

#[test]
fn modes_read_only_direct_and_off_behave_as_configured() {
    // 1. read-only: reads work, writes are hard-refused.
    let ro = Env::new(
        "gh-mode-ro",
        json!({ "steps": [
            { "call": "bash", "args": { "command": "gh issue view 492" } },
            { "call": "bash", "args": { "command": "gh issue create --title x --body y" } },
            { "text": "done" }
        ]}),
    );
    ro.config("[learn]\nenabled = false\n[github]\nmode = \"read-only\"\n");
    init_git_remote(&ro.work, "https://github.com/strf0x1/construct.git");
    let (gh, _) = install_fake_gh(&ro);
    let out = ro.run_with(&[("CONSTRUCT_GH_BIN", gh.to_str().unwrap())], &["run", "--no-learn", "ro"]);
    assert!(out.status.success(), "{}", text(&out));
    let reqs = ro.requests();
    assert!(last_tool_result(&reqs[1]).contains("Issue #492"));
    assert!(last_tool_result(&reqs[2]).contains("read-only"));

    // 2. direct: injects GH_TOKEN from configured secret and isolated GH_CONFIG_DIR.
    let direct = Env::new(
        "gh-mode-direct",
        json!({ "steps": [
            { "call": "bash", "args": { "command": "printf 'HAS_TOKEN=%s CFG=%s' \"$([ -n \"$GH_TOKEN\" ] && echo yes || echo no)\" \"$GH_CONFIG_DIR\"" } },
            { "text": "done" }
        ]}),
    );
    direct.config("[learn]\nenabled = false\n[github]\nmode = \"direct\"\ntoken = { secret = \"TEST_GH_PAT\" }\n");
    let out = direct.run_with(&[("TEST_GH_PAT", FAKE_TOKEN)], &["run", "--no-learn", "direct"]);
    assert!(out.status.success(), "{}", text(&out));
    let r1 = last_tool_result(&direct.requests()[1]);
    assert!(r1.contains("HAS_TOKEN=yes"), "{r1}");
    assert!(r1.contains("gh-direct-config"), "{r1}");

    // 3. off: no broker shim env var and no token.
    let off = Env::new(
        "gh-mode-off",
        json!({ "steps": [
            { "call": "bash", "args": { "command": "printf 'BROKER=%s TOKEN=%s' \"$CONSTRUCT_GH_BROKER\" \"$GH_TOKEN\"" } },
            { "text": "done" }
        ]}),
    );
    off.config("[learn]\nenabled = false\n[github]\nmode = \"off\"\n");
    let out = off.run_with(&[], &["run", "--no-learn", "off"]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(last_tool_result(&off.requests()[1]).trim(), "BROKER= TOKEN=");
}
