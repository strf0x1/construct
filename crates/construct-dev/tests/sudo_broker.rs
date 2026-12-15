//! End-to-end tests for the host-side `sudo` broker and masked TUI password
//! dialog (#519, ADR 0091).
//!
//! A fake host `sudo` executable (`CONSTRUCT_SUDO_BIN`, installed outside the
//! workspace) emulates `/usr/bin/sudo -S -k -p <sentinel> [flags] -- <cmd>`,
//! allowing tests to prove `-k` enforcement, wrong-password retries, short
//! password redaction (< 8 chars), scrolling and anti-spoofing in the TUI,
//! `PauseableTimer` pausing, zero password persistence/leakage, and clean
//! refusal for headless runs and rejected flags.

use crate::common::*;
use construct_dev::drive;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

/// Create a fake host `sudo` outside the workspace (so `host_sudo_bin` trusts
/// it) that checks `-S`, `-k`, `-p <sentinel>`, validates stdin password
/// against `expected_password`, and logs every host invocation.
fn install_fake_sudo(env: &Env, expected_password: &str) -> (PathBuf, PathBuf) {
    let dir = env.dir.join("host-bin");
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("sudo.log");
    let bin = dir.join("sudo");
    let script = format!(
        r#"#!/bin/sh
has_s=no
has_k=no
prompt=""
target_user="root"
while [ $# -gt 0 ]; do
    case "$1" in
        -S) has_s=yes; shift ;;
        -k) has_k=yes; shift ;;
        -p) prompt="$2"; shift 2 ;;
        -u) target_user="$2"; shift 2 ;;
        -g) shift 2 ;;
        -H|-E|-P) shift ;;
        --) shift; break ;;
        *) break ;;
    esac
done
printf '%s' "$prompt" >&2
IFS= read -r pw
if [ "$pw" != '{expected_password}' ]; then
    printf 'AUTH=fail HAS_S=%s HAS_K=%s USER=%s CWD=%s\n' "$has_s" "$has_k" "$target_user" "$(pwd)" >> '{log}'
    printf 'Sorry, try again.\n%ssudo: 1 incorrect password attempt\n' "$prompt" >&2
    exit 1
fi
printf 'AUTH=ok HAS_S=%s HAS_K=%s USER=%s CWD=%s ASKPASS=%s BROKER=%s CMD=%s\n' \
    "$has_s" "$has_k" "$target_user" "$(pwd)" "$SUDO_ASKPASS" "$CONSTRUCT_SUDO_BROKER" "$*" >> '{log}'
sub="$1"
shift
case "$sub" in
    ok)
        printf 'sudo-ok user=%s\n' "$target_user"
        exit 0
        ;;
    echo-secret)
        printf 'out-leaked=%s ok\n' "$pw"
        printf 'err-leaked=%s\n' "$pw" >&2
        exit 0
        ;;
    echo-args)
        printf 'ARGS_OK user=%s cwd=%s args=%s\n' "$target_user" "$(pwd)" "$*"
        exit 0
        ;;
    read-stdin)
        data=$(cat)
        printf 'STDIN_OK=%s\n' "$data"
        exit 0
        ;;
    fail-cmd)
        printf 'command failed cleanly\n' >&2
        exit 42
        ;;
    *)
        printf 'ran: %s %s\n' "$sub" "$*"
        exit 0
        ;;
esac
"#,
        log = log.display()
    );
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    (bin, log)
}

fn tui(env: &Env, extra: &[(&str, &str)]) -> drive::Driver {
    let mut vars = env.env();
    vars.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    drive::Driver::spawn(&[construct().display().to_string()], &vars, Some(env.work.to_str().unwrap()), 100, 30)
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
fn tui_sudo_masks_password_scrolls_sanitizes_pauses_timeout_and_scrubs_short_password() {
    // 4-char password intentionally below guard/vault.rs's 8-char floor.
    let pw = "pw42";
    // Long command with -u, ANSI ESC, \r, and bidi RLO to test scrolling & anti-spoofing.
    let long_tail = "segment ".repeat(70);
    let spoof_cmd =
        format!("sudo -u www-data echo-args $'safe\\r\\e[2Khidden\\xe2\\x80\\xaeevil' \"{long_tail}FINAL_TAIL_TOKEN\"");
    let env = Env::new(
        "sudo-tui-full",
        json!({ "steps": [
            { "call": "bash", "args": { "command": spoof_cmd, "timeout": 2 } },
            { "call": "bash", "args": { "command": "sudo echo-secret" } },
            { "call": "bash", "args": { "command": "printf 'piped-payload' | sudo read-stdin" } },
            { "call": "bash", "args": { "command": "sudo fail-cmd" } },
            { "text": "all sudo calls done" }
        ]}),
    );
    env.config("[learn]\nenabled = false\n[github]\nmode = \"off\"\n");
    let (sudo_bin, log) = install_fake_sudo(&env, pw);

    let mut d = tui(&env, &[("CONSTRUCT_SUDO_BIN", sudo_bin.to_str().unwrap())]);
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {w3}
type run privileged task
key enter
wait "SUDO" {w6}
# Transcript context stays visible above the bounded panel.
expect "run privileged task"
expect "www-data"
expect "rows 1–"
expect "↑/↓ to scroll"
# Anti-spoofing escapes control sequences and bidi RLO visibly.
expect \r\u{{1b}}[2K
expect \u{{202e}}
# Wait longer than the 2s bash timeout to prove PauseableTimer paused.
sleep 2500
# Scroll to the bottom of the long command to verify FINAL_TAIL_TOKEN is inspectable.
key end
sleep 150
expect "FINAL_TAIL_TOKEN"
# Type 4-char password; bullets appear and raw password never renders.
type {pw}
sleep 150
expect "Password: ••••"
key enter
# Second sudo call must prompt again (-k, no silent credential reuse).
wait "$ sudo echo-secret" {w6}
sleep 600
type {pw}
key enter
# Third sudo call forwards piped stdin cleanly.
wait "$ sudo read-stdin" {w6}
sleep 600
type {pw}
key enter
# Fourth sudo call exits 42 after valid auth (must not re-prompt as wrong password).
wait "$ sudo fail-cmd" {w6}
sleep 600
type {pw}
key enter
wait "all sudo calls done" {w6}
"#,
            w3 = budget(3000),
            w6 = budget(6000),
        ),
    );
    quit(&mut d);

    let reqs = env.requests();
    let r1 = last_tool_result(&reqs[1]);
    assert!(r1.contains("ARGS_OK user=www-data"), "first sudo succeeded without timeout: {r1}");
    assert!(r1.contains("FINAL_TAIL_TOKEN"), "{r1}");

    let r2 = last_tool_result(&reqs[2]);
    assert!(r2.contains("[REDACTED:SUDO_PASSWORD]"), "short password must be scrubbed: {r2}");
    assert!(!r2.contains(pw), "raw short password leaked to model: {r2}");

    let r3 = last_tool_result(&reqs[3]);
    assert!(r3.contains("STDIN_OK=piped-payload"), "piped stdin should reach sudo command: {r3}");

    let r4 = last_tool_result(&reqs[4]);
    assert!(r4.contains("command failed cleanly") && r4.contains("[exit 42]"), "{r4}");
    assert!(!r4.contains("__CONSTRUCT_SUDO_PROMPT_"), "internal sentinel leaked: {r4}");

    // Nothing sent to the model or written to journal.sqlite may ever contain the password.
    let all_reqs = serde_json::to_string(&reqs).unwrap();
    assert!(!all_reqs.contains(pw), "password leaked into model requests");
    assert!(!all_reqs.contains("__CONSTRUCT_SUDO_PROMPT_"), "sentinel leaked into model requests");

    let rows = env.journal();
    let op_rows: Vec<&serde_json::Value> = rows.iter().filter(|r| r.ty == "operation").map(|r| &r.payload).collect();
    assert!(op_rows.len() >= 4, "expected sudo operation audit rows: {op_rows:#?}");
    assert!(op_rows.iter().all(|p| p["operation"] == "sudo" && p["decision"] == "once"), "{op_rows:#?}");
    for row in &rows {
        let s = row.payload.to_string();
        assert!(!s.contains(pw), "password leaked into journal.sqlite: {s}");
    }

    // Verify every host invocation passed -S and -k and stripped SUDO_ASKPASS / CONSTRUCT_SUDO_BROKER.
    let logged = std::fs::read_to_string(&log).unwrap();
    let ok_lines: Vec<&str> = logged.lines().filter(|l| l.starts_with("AUTH=ok")).collect();
    assert_eq!(ok_lines.len(), 4, "{logged}");
    for line in ok_lines {
        assert!(line.contains("HAS_S=yes") && line.contains("HAS_K=yes"), "{line}");
        assert!(line.contains("ASKPASS= ") && line.contains("BROKER= "), "{line}");
    }
    assert!(logged.contains("USER=www-data"), "{logged}");
}

#[test]
fn tui_sudo_retries_wrong_password_up_to_three_times_and_esc_denies_without_cancelling_turn() {
    let pw = "ok7";
    let env = Env::new(
        "sudo-tui-retry-deny",
        json!({ "steps": [
            { "call": "bash", "args": { "command": "sudo ok" } },
            { "call": "bash", "args": { "command": "sudo ok" } },
            { "call": "bash", "args": { "command": "sudo ok" } },
            { "text": "retry and deny done" }
        ]}),
    );
    env.config("[learn]\nenabled = false\n[github]\nmode = \"off\"\n");
    let (sudo_bin, _) = install_fake_sudo(&env, pw);

    let mut d = tui(&env, &[("CONSTRUCT_SUDO_BIN", sudo_bin.to_str().unwrap())]);
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {w3}
type test retries
key enter
# Call 1: wrong password once, then right password.
wait "SUDO" {w6}
sleep 600
type bad1
key enter
wait "Incorrect password — try again" {w6}
expect "attempt 2/3"
sleep 600
type {pw}
key enter
gone "Incorrect password — try again" {w4}
# Call 2: three wrong passwords -> fails cleanly after 3 attempts.
wait "SUDO" {w6}
sleep 600
type w1
key enter
wait "attempt 2/3" {w6}
sleep 600
type w2
key enter
wait "attempt 3/3" {w6}
sleep 600
type w3
key enter
gone "attempt 3/3" {w4}
# Call 3: press Esc -> denies this sudo call without cancelling the turn.
wait "SUDO" {w6}
sleep 600
key esc
wait "denied: sudo ok" {w4}
wait "retry and deny done" {w6}
"#,
            w3 = budget(3000),
            w4 = budget(4000),
            w6 = budget(6000),
        ),
    );
    quit(&mut d);

    let reqs = env.requests();
    assert!(
        last_tool_result(&reqs[1]).contains("sudo-ok"),
        "call 1 succeeded on retry: {}",
        last_tool_result(&reqs[1])
    );
    let r2 = last_tool_result(&reqs[2]);
    assert!(r2.contains("authentication failed after 3 attempts"), "{r2}");
    assert!(!r2.contains("Sorry, try again") && !r2.contains("__CONSTRUCT_SUDO_PROMPT_"), "{r2}");
    let r3 = last_tool_result(&reqs[3]);
    assert!(r3.contains("denied by the user"), "{r3}");

    // None of the typed passwords (valid or mistyped) may leak to requests or journal.
    let all_reqs = serde_json::to_string(&reqs).unwrap();
    for secret in [pw, "bad1", "w1", "w2", "w3"] {
        assert!(!all_reqs.contains(secret), "secret {secret:?} leaked into requests");
    }
}

#[test]
fn headless_runs_and_rejected_flags_fail_cleanly_without_hanging() {
    let env = Env::new(
        "sudo-headless-flags",
        json!({ "steps": [
            { "call": "bash", "args": { "command": "sudo ok" } },
            { "call": "bash", "args": { "command": "sudo -i" } },
            { "call": "bash", "args": { "command": "sudo -s" } },
            { "call": "bash", "args": { "command": "sudo -b echo hi" } },
            { "call": "bash", "args": { "command": "sudo -v" } },
            { "call": "bash", "args": { "command": "sudo -e /etc/hosts" } },
            { "call": "bash", "args": { "command": "sudoedit /etc/hosts" } },
            { "text": "headless done" }
        ]}),
    );
    env.config("[learn]\nenabled = false\n[github]\nmode = \"off\"\n");
    let (sudo_bin, log) = install_fake_sudo(&env, "pw42");

    let out = env.run_with(&[("CONSTRUCT_SUDO_BIN", sudo_bin.to_str().unwrap())], &["run", "--no-learn", "check sudo"]);
    assert!(out.status.success(), "{}", text(&out));

    let reqs = env.requests();
    assert!(
        last_tool_result(&reqs[1]).contains("requires an interactive local TUI session"),
        "{}",
        last_tool_result(&reqs[1])
    );
    assert!(last_tool_result(&reqs[2]).contains("-i"), "{}", last_tool_result(&reqs[2]));
    assert!(last_tool_result(&reqs[3]).contains("-s"), "{}", last_tool_result(&reqs[3]));
    assert!(last_tool_result(&reqs[4]).contains("-b"), "{}", last_tool_result(&reqs[4]));
    assert!(last_tool_result(&reqs[5]).contains("-v"), "{}", last_tool_result(&reqs[5]));
    assert!(last_tool_result(&reqs[6]).contains("-e"), "{}", last_tool_result(&reqs[6]));
    assert!(last_tool_result(&reqs[7]).contains("sudoedit"), "{}", last_tool_result(&reqs[7]));

    assert!(!log.exists(), "host sudo must never be spawned for headless runs or rejected flags");
}

#[test]
fn tui_sudo_paste_lands_in_the_masked_dialog_not_the_composer() {
    let pw = "pw42";
    let env = Env::new(
        "sudo-tui-paste",
        json!({ "steps": [
            { "call": "bash", "args": { "command": "sudo echo-args", "timeout": 5 } },
            { "text": "paste done" }
        ]}),
    );
    env.config("[learn]\nenabled = false\n[github]\nmode = \"off\"\n");
    let (sudo_bin, log) = install_fake_sudo(&env, pw);

    let mut d = tui(&env, &[("CONSTRUCT_SUDO_BIN", sudo_bin.to_str().unwrap())]);
    // The bracketed-paste sequence a real terminal sends: crossterm decodes it
    // into a paste event routed through App::paste, which must hand it to the
    // prompt queue — or the password sits in plain text in the composer,
    // sendable to the model (#519 review F1).
    let paste = "\u{1b}[200~pw42\u{1b}[201~";
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {w3}
type run privileged task
key enter
wait "SUDO" {w6}
sleep 600
type {paste}
sleep 150
expect "Password: ••••"
key enter
wait "paste done" {w6}
"#,
            paste = paste,
            w3 = budget(3000),
            w6 = budget(6000),
        ),
    );
    quit(&mut d);

    // The pasted password authenticated the call (the fake sudo accepts only
    // the exact password) and never reached the model or the journal.
    let reqs = env.requests();
    let r1 = last_tool_result(&reqs[1]);
    assert!(r1.contains("ARGS_OK"), "pasted password should authenticate: {r1}");
    let all_reqs = serde_json::to_string(&reqs).unwrap();
    assert!(!all_reqs.contains(pw), "pasted password leaked into model requests");
    let logged = std::fs::read_to_string(&log).unwrap();
    assert!(logged.contains("AUTH=ok"), "{logged}");
    for row in env.journal() {
        let s = row.payload.to_string();
        assert!(!s.contains(pw), "pasted password leaked into journal.sqlite: {s}");
    }
}
