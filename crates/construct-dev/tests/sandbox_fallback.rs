//! A machine that can't sandbox shell commands (a kernel without Landlock,
//! ADR 0086): `[sandbox] fallback` runs them without one and says so,
//! refuses them before anything spawns, or asks once, and a "no" (or nobody
//! to ask) holds for the session. `CONSTRUCT_SANDBOX_PROBE=missing` stands in
//! for such a kernel on any machine.

use crate::common::*;
use serde_json::json;

const MISSING: (&str, &str) = ("CONSTRUCT_SANDBOX_PROBE", "missing");

fn tool_results(env: &Env) -> Vec<String> {
    let last = env.requests().pop().unwrap();
    last["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| m["content"].as_str().unwrap_or("").to_string())
        .collect()
}

fn system_prompt(env: &Env) -> String {
    env.requests()[0]["messages"][0]["content"].as_str().unwrap_or("").to_string()
}

fn manifest_fallback(env: &Env) -> serde_json::Value {
    let row = env.journal().into_iter().find(|r| r.ty == "manifest").unwrap();
    row.payload["sandbox_fallback"].clone()
}

#[test]
fn off_runs_commands_without_a_sandbox_and_says_so() {
    // construct's own home is out of a sandboxed command's reach; without one
    // it is not, which is the risk the warning names.
    let config = Env::dir_for("fallback-off").join("home").join("config.toml");
    let env = Env::new(
        "fallback-off",
        json!({ "steps": [
            { "call": "shell", "args": { "command": format!("cat {}", config.display()) } },
            { "text": "done" }
        ] }),
    );
    env.config("[sandbox]\nfallback = \"off\"\n");
    let out = env.run_with(&[MISSING], &["run", "--no-learn", "read the config"]);
    assert!(out.status.success(), "{}", text(&out));

    let results = tool_results(&env);
    assert!(results[0].contains("fallback = \"off\""), "the command ran unconfined: {results:#?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("warning:") && stderr.contains("the sandbox is off"), "{stderr}");
    assert!(system_prompt(&env).contains("None: this computer can't sandbox commands"));
    assert_eq!(manifest_fallback(&env), "off");
}

#[test]
fn refuse_never_spawns_a_command_and_tells_the_model_to_stop() {
    let env = Env::new(
        "fallback-refuse",
        json!({ "steps": [
            { "call": "shell", "args": { "command": "touch refused-marker" } },
            { "call": "shell", "args": { "command": "touch refused-marker" } },
            { "text": "done" }
        ] }),
    );
    env.config("[sandbox]\nfallback = \"refuse\"\n");
    let out = env.run_with(&[MISSING], &["run", "--no-learn", "touch it"]);
    assert!(out.status.success(), "{}", text(&out));

    assert!(!env.work.join("refused-marker").exists(), "nothing was spawned");
    for r in tool_results(&env) {
        assert!(r.contains("[sandbox] fallback = \"refuse\""), "{r}");
        assert!(r.contains("Don't call bash again this session"), "{r}");
    }
    assert!(env.journal().iter().all(|r| r.ty != "operation"), "refuse never asks");
    assert!(system_prompt(&env).contains("bash won't run. Use the file tools"));
    assert_eq!(manifest_fallback(&env), "refuse");
}

#[test]
fn ask_with_nobody_to_answer_is_a_no_that_holds_for_the_session() {
    let env = Env::new(
        "fallback-ask",
        json!({ "steps": [
            { "call": "shell", "args": { "command": "touch asked-marker" } },
            { "call": "shell", "args": { "command": "touch asked-marker" } },
            { "text": "done" }
        ] }),
    );
    let out = env.run_with(&[MISSING], &["run", "--no-learn", "touch it"]);
    assert!(out.status.success(), "{}", text(&out));

    assert!(!env.work.join("asked-marker").exists(), "nothing was spawned");
    let ops: Vec<Row> = env.journal().into_iter().filter(|r| r.ty == "operation").collect();
    assert_eq!(ops.len(), 1, "asked once, then remembered: {ops:#?}");
    assert_eq!(ops[0].payload["operation"], "sandbox.off");
    assert_eq!(ops[0].payload["decision"], "deny");
    for r in tool_results(&env) {
        assert!(r.contains("running them without one was not allowed"), "{r}");
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("The first one asks"), "{stderr}");
    assert!(system_prompt(&env).contains("The first bash call asks the user"));
    assert_eq!(manifest_fallback(&env), "ask", "ask is the default");
}

#[test]
fn a_machine_with_a_sandbox_ignores_the_fallback() {
    let env = Env::new(
        "fallback-unused",
        json!({ "steps": [
            { "call": "shell", "args": { "command": "echo sandboxed-ok" } },
            { "text": "done" }
        ] }),
    );
    env.config("[sandbox]\nfallback = \"refuse\"\n");
    let out = env.run(&["run", "--no-learn", "echo"]);
    assert!(out.status.success(), "{}", text(&out));

    assert_eq!(tool_results(&env)[0].trim(), "sandboxed-ok");
    assert!(!String::from_utf8_lossy(&out.stderr).contains("warning:"));
    assert!(!system_prompt(&env).contains("can't sandbox"));
    assert!(manifest_fallback(&env).is_null(), "absent when the machine has a sandbox");
}
