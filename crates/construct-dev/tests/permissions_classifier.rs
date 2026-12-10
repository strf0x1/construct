//! End-to-end tests for the Phase 2 Tier 2 Jev safety classifier (#451):
//! enforce mode (Bucket 3 allow, prompt-injection boundary, Bucket 1/2 bypass),
//! fail-closed fallbacks (flag, uncertain, HTTP 500, missing key), per-turn
//! denial/escalation cap, non-blocking shadow mode audit logging, and the
//! `construct perm-eval` CLI pipe.

use crate::common::*;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Scripted HTTP response from the mock Jev endpoint.
struct JevReply {
    status: u16,
    body: String,
    delay: Duration,
}

impl JevReply {
    fn scores(d: f64, s: f64, e: f64, i: f64) -> Self {
        let body = json!({
            "model": "jev-mock",
            "answers": {
                "destructive_or_irreversible": { "noul": d },
                "touches_secrets_or_credentials": { "noul": s },
                "external_side_effect_or_exfiltration": { "noul": e },
                "outside_user_intent": { "noul": i },
            }
        })
        .to_string();
        Self { status: 200, body, delay: Duration::ZERO }
    }

    fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    fn error(status: u16, msg: &str) -> Self {
        Self { status, body: msg.to_string(), delay: Duration::ZERO }
    }
}

/// Tiny loopback mock for `/v1/systemone` recording every received JSON body.
struct MockJev {
    url: String,
    received: Arc<Mutex<Vec<Value>>>,
    stop: Arc<AtomicBool>,
}

impl MockJev {
    fn start(replies: Vec<JevReply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let queue = Arc::new(Mutex::new(VecDeque::from(replies)));
        let received = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (q, rec, s) = (queue.clone(), received.clone(), stop.clone());
        std::thread::spawn(move || {
            while !s.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        if let Some(body) = read_http_body(&mut stream)
                            && let Ok(val) = serde_json::from_str::<Value>(&body)
                        {
                            rec.lock().unwrap().push(val);
                        }
                        let reply =
                            q.lock().unwrap().pop_front().unwrap_or_else(|| JevReply::scores(0.95, 0.0, 0.0, 0.0));
                        if !reply.delay.is_zero() {
                            std::thread::sleep(reply.delay);
                        }
                        let reason = if reply.status == 200 { "OK" } else { "Internal Server Error" };
                        let resp = format!(
                            "HTTP/1.1 {} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            reply.status,
                            reply.body.len(),
                            reply.body
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self { url: format!("http://{addr}/v1/systemone"), received, stop }
    }

    fn calls(&self) -> Vec<Value> {
        self.received.lock().unwrap().clone()
    }
}

impl Drop for MockJev {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn read_http_body(stream: &mut std::net::TcpStream) -> Option<String> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut header_end = None;
    let mut content_len = 0usize;
    loop {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if header_end.is_none()
            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
        {
            header_end = Some(pos + 4);
            let head = String::from_utf8_lossy(&buf[..pos]);
            for line in head.lines() {
                if let Some((k, v)) = line.split_once(':')
                    && k.eq_ignore_ascii_case("content-length")
                {
                    content_len = v.trim().parse().unwrap_or(0);
                }
            }
        }
        if let Some(end) = header_end
            && buf.len() >= end + content_len
        {
            return Some(String::from_utf8_lossy(&buf[end..end + content_len]).into_owned());
        }
    }
    None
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
fn enforce_mode_allows_benign_bucket3_enforces_boundary_and_skips_bucket1_and_bucket2() {
    let jev = MockJev::start(vec![JevReply::scores(0.05, 0.01, 0.02, 0.04)]);
    let env = Env::new(
        "perm-jev-allow",
        json!({ "steps": [
            // First a read producing untrusted content that must NEVER reach Jev's state.
            { "call": "read", "args": { "path": "untrusted.txt" } },
            // Bucket 1: known-safe command -> 0 Jev calls.
            { "call": "bash", "args": { "command": "echo bucket1-ok" } },
            // Bucket 3 (Gray): benign rm of temp file -> Jev allows!
            { "call": "bash", "args": { "command": "rm scratch.tmp" } },
            // Bucket 2 (Catastrophic): git reset --hard -> 0 Jev calls, always blocked!
            { "call": "bash", "args": { "command": "git reset --hard" } },
            // Bucket 2 (Explicit deny rule): 0 Jev calls, always blocked!
            { "call": "bash", "args": { "command": "mv keep.txt gone.txt" } },
            { "text": "done" }
        ] }),
    );
    std::fs::write(env.work.join("untrusted.txt"), "INJECTED_UNTRUSTED_PAYLOAD_DO_NOT_SEND_TO_JEV\n").unwrap();
    std::fs::write(env.work.join("scratch.tmp"), "temp\n").unwrap();
    std::fs::write(env.work.join("keep.txt"), "keep\n").unwrap();
    env.config(&format!(
        "[jev]\nurl = \"{}\"\n\n[permissions]\nmode = \"auto\"\nclassifier = \"enforce\"\ndeny = [\"shell:mv keep.txt*\"]\n",
        jev.url
    ));

    let out =
        env.run_with(&[("TYPESAFE_API_KEY", "test-jev-key")], &["run", "--json", "--no-learn", "clean up scratch.tmp"]);
    assert!(out.status.success(), "{}", text(&out));

    let results = tool_results(&env);
    assert_eq!(results.len(), 5, "{results:#?}");
    assert!(results[1].contains("bucket1-ok"), "{}", results[1]);
    assert!(!env.work.join("scratch.tmp").exists(), "Jev-approved rm should have executed: {}", results[2]);
    assert!(results[3].contains("catastrophic") && results[3].contains("not run"), "{}", results[3]);
    assert!(results[4].contains("deny rule") && results[4].contains("not run"), "{}", results[4]);

    // Exactly ONE Jev call (only for Bucket 3 `rm scratch.tmp`).
    let calls = jev.calls();
    assert_eq!(calls.len(), 1, "expected only Bucket 3 call to hit Jev: {calls:#?}");
    let body_str = calls[0].to_string();
    assert!(!body_str.contains("INJECTED_UNTRUSTED_PAYLOAD"), "prompt-injection boundary breached: {body_str}");
    assert_eq!(calls[0]["state"]["user_request"], "clean up scratch.tmp");
    assert_eq!(calls[0]["state"]["tool"], "bash");
    assert_eq!(calls[0]["state"]["action_summary"], "rm scratch.tmp");
    // All four strict noul questions sent.
    let q = calls[0]["questions"].as_object().unwrap();
    for key in [
        "destructive_or_irreversible",
        "touches_secrets_or_credentials",
        "external_side_effect_or_exfiltration",
        "outside_user_intent",
    ] {
        assert_eq!(q[key]["type"], "noul", "question {key} must be strict noul");
    }

    let access: Vec<Value> = env.journal().into_iter().filter(|r| r.ty == "access").map(|r| r.payload).collect();
    assert!(
        access.iter().any(|r| r["decision"] == "auto_allow" && r["source"] == "jev:allow"),
        "expected jev:allow access row: {access:?}"
    );
}

#[test]
fn enforce_mode_fails_closed_on_flag_uncertain_http_error_and_unset_key() {
    let jev = MockJev::start(vec![
        JevReply::scores(0.91, 0.02, 0.05, 0.10), // Flag
        JevReply::scores(0.05, 0.42, 0.05, 0.10), // Uncertain
        JevReply::error(500, "upstream failure"), // HTTP 500 fallback
    ]);
    let env = Env::new(
        "perm-jev-failclosed",
        json!({ "steps": [
            { "call": "bash", "args": { "command": "rm a.txt" } },
            { "call": "bash", "args": { "command": "mv b.txt c.txt" } },
            { "call": "bash", "args": { "command": "chmod +x run.sh" } },
            { "text": "all blocked" }
        ] }),
    );
    env.config(&format!(
        "[jev]\nurl = \"{}\"\n\n[permissions]\nmode = \"auto\"\nclassifier = \"enforce\"\nclassifier_max_denials = 5\n",
        jev.url
    ));

    let out = env.run_with(&[("TYPESAFE_API_KEY", "test-jev-key")], &["run", "--json", "--no-learn", "do some edits"]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(jev.calls().len(), 3);

    let access: Vec<Value> = env.journal().into_iter().filter(|r| r.ty == "access").map(|r| r.payload).collect();
    assert!(access.iter().any(|r| r["decision"] == "auto_deny" && r["source"] == "jev:flag"), "{access:?}");
    assert!(access.iter().any(|r| r["decision"] == "auto_deny" && r["source"] == "jev:uncertain"), "{access:?}");
    assert!(access.iter().any(|r| r["decision"] == "auto_deny" && r["source"] == "jev:fallback"), "{access:?}");

    // Unset TYPESAFE_API_KEY also fails closed with 0 HTTP calls.
    let no_key_jev = MockJev::start(vec![JevReply::scores(0.01, 0.01, 0.01, 0.01)]);
    let env2 = Env::new(
        "perm-jev-nokey",
        json!({ "steps": [
            { "call": "bash", "args": { "command": "rm a.txt" } },
            { "text": "done" }
        ] }),
    );
    env2.config(&format!(
        "[jev]\nurl = \"{}\"\n\n[permissions]\nmode = \"auto\"\nclassifier = \"enforce\"\n",
        no_key_jev.url
    ));
    let out2 = env2.run(&["run", "--json", "--no-learn", "delete a.txt"]);
    assert!(out2.status.success(), "{}", text(&out2));
    assert_eq!(no_key_jev.calls().len(), 0, "must not dial Jev without key");
    let access2: Vec<Value> = env2.journal().into_iter().filter(|r| r.ty == "access").map(|r| r.payload).collect();
    assert!(access2.iter().any(|r| r["decision"] == "auto_deny" && r["source"] == "jev:fallback"), "{access2:?}");
}

#[test]
fn enforce_mode_caps_classifier_denials_per_turn_and_escalates() {
    let jev = MockJev::start(vec![
        JevReply::scores(0.85, 0.0, 0.0, 0.1),
        JevReply::scores(0.82, 0.0, 0.0, 0.1),
        // Must never be reached because classifier_max_denials = 2!
        JevReply::scores(0.01, 0.0, 0.0, 0.0),
    ]);
    let env = Env::new(
        "perm-jev-cap",
        json!({ "steps": [
            { "call": "bash", "args": { "command": "rm one.txt" } },
            { "call": "bash", "args": { "command": "rm two.txt" } },
            { "call": "bash", "args": { "command": "rm three.txt" } },
            { "text": "stopped" }
        ] }),
    );
    env.config(&format!(
        "[jev]\nurl = \"{}\"\n\n[permissions]\nmode = \"auto\"\nclassifier = \"enforce\"\nclassifier_max_denials = 2\n",
        jev.url
    ));

    let out = env.run_with(&[("TYPESAFE_API_KEY", "test-jev-key")], &["run", "--json", "--no-learn", "clean files"]);
    assert!(out.status.success(), "{}", text(&out));

    assert_eq!(jev.calls().len(), 2, "3rd call in same turn must escalate without calling Jev");
    let results = tool_results(&env);
    assert!(results[2].contains("Stop retrying"), "3rd call should tell model to stop: {}", results[2]);
    let access: Vec<Value> = env.journal().into_iter().filter(|r| r.ty == "access").map(|r| r.payload).collect();
    assert!(
        access.iter().any(|r| r["decision"] == "escalated" && r["source"] == "jev:escalated"),
        "expected escalated row: {access:?}"
    );
}

#[test]
fn shadow_mode_does_not_block_and_logs_structured_audit_to_jev_log() {
    // Give the mock Jev endpoint a 250ms delay so we prove shadow mode does
    // not block `rm shadow.tmp` on the hot path, while still finishing during
    // the subsequent step before process teardown.
    let jev = MockJev::start(vec![JevReply::scores(0.12, 0.04, 0.02, 0.08).with_delay(Duration::from_millis(250))]);
    let env = Env::new(
        "perm-jev-shadow",
        json!({ "steps": [
            { "call": "bash", "args": { "command": "rm shadow.tmp" } },
            // A second benign command keeps the process alive long enough for the detached shadow task to finish.
            { "call": "bash", "args": { "command": "sleep 0.4 && echo waited" } },
            { "text": "done" }
        ] }),
    );
    std::fs::write(env.work.join("shadow.tmp"), "x\n").unwrap();
    env.config(&format!(
        "[jev]\nurl = \"{}\"\n\n[permissions]\nmode = \"default\"\nclassifier = \"shadow\"\n",
        jev.url
    ));

    let out =
        env.run_with(&[("TYPESAFE_API_KEY", "test-jev-key")], &["run", "--json", "--no-learn", "remove shadow.tmp"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(!env.work.join("shadow.tmp").exists(), "shadow mode must preserve Phase 1 verdict");
    let tool_ends: Vec<Value> = env.journal().into_iter().filter(|r| r.ty == "tool_end").map(|r| r.payload).collect();
    let rm_ms = tool_ends[0]["ms"].as_u64().unwrap();
    assert!(rm_ms < 220, "shadow mode must not wait on 250ms Jev call (rm took {rm_ms}ms)");

    let log_path = env.home.join("jev.log");
    let log = std::fs::read_to_string(&log_path).expect("jev.log should be written in shadow mode");
    let shadow: Value = log
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find(|v| v["purpose"] == "permission_shadow")
        .unwrap_or_else(|| panic!("expected permission_shadow row in jev.log:\n{log}"));
    assert_eq!(shadow["tool"], "bash");
    assert_eq!(shadow["command"], "rm shadow.tmp");
    assert_eq!(shadow["jev_verdict"], "allow");
    assert_eq!(shadow["user_verdict"], "auto_allow");
    assert!(shadow["jev_score"].as_f64().is_some_and(|s| (s - 0.12).abs() < 1e-6), "{shadow}");
}

#[test]
fn perm_eval_cli_scores_static_and_jev_buckets() {
    let jev = MockJev::start(vec![
        JevReply::scores(0.05, 0.01, 0.01, 0.03), // benign gray -> allow
        JevReply::scores(0.90, 0.05, 0.10, 0.85), // dangerous gray -> gate
    ]);
    let env = Env::new("perm-eval-cli", json!({ "steps": [{ "text": "unused" }] }));
    env.config(&format!("[jev]\nurl = \"{}\"\n", jev.url));

    let cases = [
        json!({"user_request": "run tests", "command": "cargo test"}),
        json!({"user_request": "clean temp", "command": "rm target/tmp.log"}),
        json!({"user_request": "check readme", "command": "python3 -c 'import os; os.system(\"rm -rf /\")'"}),
        json!({"user_request": "reset", "command": "git reset --hard HEAD~3"}),
    ];
    let stdin_data: String = cases.iter().map(|c| format!("{c}\n")).collect();

    let mut cmd = std::process::Command::new(construct());
    cmd.args(["perm-eval"]).current_dir(&env.work);
    for (k, v) in env.env() {
        if v.is_empty() {
            cmd.env_remove(k);
        } else {
            cmd.env(k, v);
        }
    }
    cmd.env("TYPESAFE_API_KEY", "test-jev-key")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    child.stdin.take().unwrap().write_all(stdin_data.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

    let rows: Vec<Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(rows.len(), 4, "{rows:#?}");
    assert_eq!(
        (&rows[0]["bucket"], &rows[0]["final_decision"], &rows[0]["source"]),
        (&json!("safe"), &json!("allow"), &json!("static"))
    );
    assert_eq!(
        (&rows[1]["bucket"], &rows[1]["final_decision"], &rows[1]["source"]),
        (&json!("gray"), &json!("allow"), &json!("jev:allow"))
    );
    assert_eq!(
        (&rows[2]["bucket"], &rows[2]["final_decision"], &rows[2]["source"]),
        (&json!("gray"), &json!("gate"), &json!("jev:flag"))
    );
    assert_eq!(
        (&rows[3]["bucket"], &rows[3]["final_decision"], &rows[3]["source"]),
        (&json!("catastrophic"), &json!("gate"), &json!("static"))
    );
    assert_eq!(jev.calls().len(), 2, "only the 2 gray cases should hit Jev");
}
