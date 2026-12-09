//! End-to-end permission modes, deterministic rules, `Request::Command`
//! gating, TUI `/mode` + status badge, and `[sandbox] network = "off"` (#451).

use crate::common::*;
use construct_dev::drive;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

fn tui(env: &Env) -> drive::Driver {
    drive::Driver::spawn(&[construct().display().to_string()], &env.env(), Some(env.work.to_str().unwrap()), 110, 34)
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

fn outside_path(test: &str, name: &str) -> PathBuf {
    Env::dir_for(test).join("outside").join(name)
}

fn make(p: &Path, content: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

fn tool_results(env: &Env) -> Vec<String> {
    let last = env.requests().into_iter().rev().find(|r| r["tools"].as_array().is_some_and(|t| !t.is_empty())).unwrap();
    last["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| m["content"].as_str().unwrap_or("").to_string())
        .collect()
}

#[test]
fn cli_mode_auto_relaxes_outside_reads_and_gates_risky_commands_headless() {
    let sibling = outside_path("perm-mode-headless", "sibling.txt");
    let env = Env::new(
        "perm-mode-headless",
        json!({ "steps": [
            { "call": "read", "args": { "path": sibling.display().to_string() } },
            { "call": "bash", "args": { "command": "git reset --hard" } },
            { "call": "bash", "args": { "command": "docker ps" } },
            { "call": "bash", "args": { "command": "echo allowed-by-rule" } },
            { "text": "all done" }
        ] }),
    );
    make(&sibling, "sibling contents\n");
    env.config("[permissions]\nallow = [\"shell:echo allowed-by-rule\"]\n");

    let out = env.run(&["--mode", "auto", "run", "--json", "--no-learn", "check files"]);
    assert!(out.status.success(), "{}", text(&out));

    let results = tool_results(&env);
    assert_eq!(results.len(), 4, "{results:#?}");
    assert!(results[0].contains("sibling contents"), "benign outside read auto-allowed: {}", results[0]);
    assert!(results[1].contains("not run") && results[1].contains("catastrophic"), "{}", results[1]);
    assert!(results[2].contains("not run") && results[2].contains("gray"), "{}", results[2]);
    assert!(results[3].contains("allowed-by-rule"), "{}", results[3]);

    let access: Vec<Value> = env.journal().into_iter().filter(|r| r.ty == "access").map(|r| r.payload).collect();
    assert!(
        access.iter().any(|r| r["decision"] == "auto_allow" && r["source"] == "auto_mode"),
        "expected auto_allow row: {access:?}"
    );
    assert!(
        access.iter().any(|r| r["decision"] == "auto_deny" && r["source"] == "risk:catastrophic"),
        "expected catastrophic auto_deny row: {access:?}"
    );
    assert!(
        access.iter().any(|r| r["decision"] == "auto_deny" && r["source"] == "risk:gray"),
        "expected gray auto_deny row: {access:?}"
    );
    assert!(
        access.iter().any(|r| r["decision"] == "auto_allow" && r["source"] == "rule:allow"),
        "expected rule:allow row: {access:?}"
    );
}

#[test]
fn tui_mode_switches_badge_auto_allows_read_and_prompts_for_flagged_command() {
    let sibling = outside_path("perm-mode-tui", "readme.txt");
    let env = Env::new(
        "perm-mode-tui",
        json!({ "steps": [
            { "call": "read", "args": { "path": sibling.display().to_string() } },
            { "call": "bash", "args": { "command": "git reset --hard HEAD~1" } },
            { "text": "finished safely" }
        ] }),
    );
    make(&sibling, "outside readme text\n");

    let mut d = tui(&env);
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {}
type /mode
wait "▸ /mode" {}
key enter
wait "permission mode: default" {}
type /mode auto
gone "▸" {}
key enter
wait "permission mode → auto" {}
expect-style "[auto]" fg=#7dcfff
type check the repo
key enter
wait "PERMISSION" {}
expect "A shell command was flagged for review:"
expect "catastrophic: git reset --hard"
expect "git reset --hard HEAD~1"
expect "Allow and run once"
sleep 600
type n
wait "denied: command (catastrophic)" {}
wait "finished safely" {}
"#,
            budget(3000),
            budget(3000),
            budget(3000),
            budget(3000),
            budget(3000),
            budget(6000),
            budget(3000),
            budget(5000),
        ),
    );
    quit(&mut d);

    let results = tool_results(&env);
    assert_eq!(results.len(), 2, "{results:#?}");
    assert!(results[0].contains("outside readme text"), "{}", results[0]);
    assert!(results[1].contains("declined"), "{}", results[1]);

    let rows = env.journal();
    assert!(rows.iter().any(|r| r.ty == "permission_mode" && r.payload["mode"] == "auto"));
    assert!(rows.iter().any(|r| r.ty == "access" && r.payload["decision"] == "auto_allow"));
    assert!(
        rows.iter().any(|r| r.ty == "access" && r.payload["access"] == "execute" && r.payload["decision"] == "deny")
    );
}

#[test]
fn sandbox_network_off_blocks_shell_tcp_connect() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let cmd = format!(
        "python3 -c 'import socket; s=socket.create_connection((\"127.0.0.1\", {port}), timeout=2); s.close(); print(\"CONNECTED\")'"
    );
    let env = Env::new(
        "sandbox-net-off",
        json!({ "steps": [
            { "call": "bash", "args": { "command": cmd } },
            { "text": "done" }
        ] }),
    );
    env.config("[sandbox]\nnetwork = \"off\"\n");
    let out = env.run(&["run", "--json", "--no-learn", "probe net"]);
    assert!(out.status.success(), "{}", text(&out));
    let results = tool_results(&env);
    assert!(
        !results[0].lines().any(|l| l.trim() == "CONNECTED"),
        "network = off should block TCP connect: {}",
        results[0]
    );
    assert!(results[0].contains("[exit 1]"), "expected non-zero exit when network blocked: {}", results[0]);
}
