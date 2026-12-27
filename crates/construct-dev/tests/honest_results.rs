//! End to end: a result never looks complete, successful or empty when
//! construct is the reason it isn't. Each test reads what the model was sent.

use crate::common::*;
use serde_json::{Value, json};
use std::path::PathBuf;

fn shell(cmd: &str) -> Value {
    json!({ "call": "bash", "args": { "command": cmd } })
}

/// A folder beside the test's workspace, so outside its sandbox.
fn outside_path(test: &str, name: &str) -> PathBuf {
    Env::dir_for(test).join("outside").join(name)
}

fn enable(groups: &[&str]) -> Value {
    json!({ "call": "enable_tools", "args": { "groups": groups } })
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

fn system(env: &Env) -> String {
    env.requests()[0]["messages"][0]["content"].as_str().unwrap().to_string()
}

#[test]
fn enable_tools_says_which_groups_did_not_come_on_and_why() {
    let env = Env::new(
        "honest-enable",
        json!({ "steps": [
            enable(&["nonsense"]),
            enable(&["mcp:broken"]),
            enable(&["memory", "nonsense"]),
            { "call": "mcp__broken__add", "args": {} },
            { "text": "done" }
        ] }),
    );
    env.config(
        "[tools]\ninitial = [\"web\"]\n[mcp.broken]\ncommand = \"/no/such/server\"\ndescription = \"never starts\"\n",
    );
    // A server that doesn't start also fails the run, so its status isn't checked.
    env.run(&["run", "--no-learn", "switch things on"]);
    let r = tool_results(&env);
    assert_eq!(r[0], "Error: not enabled: nonsense (no such group).");
    assert!(r[1].starts_with("Error: not enabled: mcp:broken (") && !r[1].contains("next step"), "{}", r[1]);
    assert!(r[2].starts_with("enabled: memory. The new tools"), "{}", r[2]);
    assert!(r[2].ends_with("not enabled: nonsense (no such group)."), "{}", r[2]);
    assert!(r[3].contains("mcp:broken is not available (") && !r[3].contains("unknown tool"), "{}", r[3]);
    let ok: Vec<bool> =
        env.journal().into_iter().filter(|e| e.ty == "tool_end").map(|e| e.payload["ok"].as_bool().unwrap()).collect();
    assert_eq!(ok, [false, false, true, false]);
}

#[test]
fn a_server_missing_from_the_default_tools_is_named_with_why() {
    let env = Env::new(
        "honest-surface",
        json!({ "steps": [
            enable(&["memory"]),
            enable(&["mcp:broken"]),
            { "call": "mcp__broken__add", "args": {} },
            { "text": "done" }
        ] }),
    );
    env.config("[mcp.broken]\ncommand = \"/no/such/server\"\ndescription = \"never starts\"\n");
    env.run(&["run", "--no-learn", "add with the broken server"]);
    let r = tool_results(&env);
    assert_eq!(r[0], "tool list unchanged; all available tools are already enabled");
    assert!(r[1].starts_with("Error: ") && r[1].contains("not enabled: mcp:broken (starting MCP server"), "{}", r[1]);
    assert!(r[2].contains("mcp:broken is not available (starting MCP server"), "{}", r[2]);
}

#[test]
fn a_blocked_network_is_stated_in_the_prompt_and_at_the_failure() {
    let env = Env::new(
        "honest-network",
        json!({ "steps": [
            shell("echo 'curl: (6) Could not resolve host: example.com' >&2; exit 6"),
            { "text": "done" }
        ] }),
    );
    env.config("[sandbox]\nnetwork = \"off\"\n");
    let out = env.run(&["run", "--no-learn", "fetch it"]);
    assert!(out.status.success(), "{}", text(&out));
    let sys = system(&env);
    assert!(sys.contains("The network is blocked for bash") && !sys.contains("network is not blocked"), "{sys}");
    let r = tool_results(&env);
    assert!(r[0].contains("[sandbox: the network is blocked for shell commands"), "{}", r[0]);
}

#[test]
fn output_too_big_to_hold_is_not_called_full() {
    // 12 MB: more than the shell tool holds, so its middle is gone.
    let env = Env::new(
        "honest-output",
        json!({ "steps": [shell("yes 0123456789abcdef | head -c 12000000"), { "text": "done" }] }),
    );
    let out = env.run(&["run", "--no-learn", "print a lot"]);
    assert!(out.status.success(), "{}", text(&out));
    let r = &tool_results(&env)[0];
    assert!(!r.contains("full output"), "{r}");
    let number = |after: &str| -> usize {
        let rest = r.split_once(after).unwrap_or_else(|| panic!("no {after:?}: {r}")).1;
        rest.chars().take_while(char::is_ascii_digit).collect::<String>().parse().unwrap()
    };
    let (dropped, kept) = (number("the middle "), number("the rest of it, "));
    // What is kept also holds one line saying where the gap is.
    assert!((12_000_000..12_000_100).contains(&(dropped + kept)), "{dropped} + {kept}");
}

#[test]
fn shell_notes_name_the_real_cause() {
    let dir = outside_path("honest-notes", "elsewhere");
    let kill = "echo 'bash: line 1: kill: (1) - Operation not permitted' >&2; exit 1";
    let env = Env::new(
        "honest-notes",
        json!({ "steps": [
            shell(kill),
            shell(kill),
            shell(kill),
            shell(&format!("cd {} && echo x > new.txt", dir.display())),
            shell("echo \"layout=[$KEYBOARD_LAYOUT] deploy=[$DEPLOY_KEY]\""),
            { "text": "done" }
        ] }),
    );
    std::fs::create_dir_all(&dir).unwrap();
    let vars = [("KEYBOARD_LAYOUT", "dvorak"), ("DEPLOY_KEY", "colemak")];
    let out = env.run_with(&vars, &["run", "--no-learn", "look around"]);
    assert!(out.status.success(), "{}", text(&out));
    let r = tool_results(&env);
    // Three blocked signals are not a hunt for a file.
    assert!(r[2].contains("signaling processes") && !r[2].contains("where the file is"), "{}", r[2]);
    // Nothing about what may run changed: the fourth block is still refused.
    assert!(r[3].contains("not run. 4 shell calls"), "{}", r[3]);
    assert!(r[4].contains("layout=[dvorak] deploy=[]"), "{}", r[4]);
    assert!(r[4].contains("[environment: $DEPLOY_KEY is set for the user but withheld"), "{}", r[4]);
    assert!(r[4].contains("[sandbox] allow_env") && !r[4].contains("colemak"), "{}", r[4]);
}

#[test]
fn a_failed_write_outside_is_not_called_a_failed_read() {
    let dir = outside_path("honest-write", "elsewhere");
    let env = Env::new(
        "honest-write",
        json!({ "steps": [shell(&format!("cd {} && echo x > new.txt", dir.display())), { "text": "done" }] }),
    );
    std::fs::create_dir_all(&dir).unwrap();
    let out = env.run(&["run", "--no-learn", "write there"]);
    assert!(out.status.success(), "{}", text(&out));
    let r = tool_results(&env);
    assert!(r[0].contains("couldn't read it or write to it"), "{}", r[0]);
    assert!(!dir.join("new.txt").exists());
}
