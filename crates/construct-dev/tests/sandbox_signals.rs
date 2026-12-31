//! The signal mask of a shell call: the sandbox helper blocks the signals it
//! waits for, and the command it launches must not inherit that. A process
//! born with TERM blocked shrugs off a plain `kill` and hangs its caller.

use crate::common::*;
use serde_json::json;

/// What the model is told a `bash` call printed.
fn shell_result(name: &str, command: &str) -> String {
    let env = Env::new(
        name,
        json!({ "steps": [
            { "call": "shell", "args": { "command": command } },
            { "text": "done" }
        ] }),
    );
    let out = env.run(&["run", "--no-learn", "probe signals"]);
    assert!(out.status.success(), "{}", text(&out));
    let last = env.requests().pop().unwrap();
    let results = last["messages"].as_array().unwrap();
    let result = results.iter().find(|m| m["role"] == "tool").unwrap();
    result["content"].as_str().unwrap().trim().to_string()
}

#[test]
#[cfg(target_os = "linux")]
fn a_command_starts_with_none_of_the_helpers_signals_blocked() {
    let line = shell_result("signal-mask", "grep SigBlk /proc/self/status");
    let mask = u64::from_str_radix(line.strip_prefix("SigBlk:").unwrap().trim(), 16).unwrap();
    // Linux signal numbers; bit n-1 of the mask is signal n.
    for (name, signal) in [("HUP", 1), ("INT", 2), ("USR1", 10), ("TERM", 15), ("CHLD", 17)] {
        assert_eq!(mask >> (signal - 1) & 1, 0, "SIG{name} is blocked: {line}");
    }
}

#[test]
fn a_plain_kill_ends_a_background_process() {
    // 143 is 128 + SIGTERM; a sleep that ignored the kill runs out and gives 0.
    let result = shell_result("signal-kill", "sleep 5 & p=$!; kill $p; wait $p; echo \"status $?\"");
    assert!(result.contains("status 143"), "{result}");
}
