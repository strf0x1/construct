//! `construct prompt` and `/prompt`: what they show is what the model gets.

use crate::common::{Env, budget, construct, text, tool_names};
use construct_dev::drive;
use serde_json::{Value, json};

fn system(req: &Value) -> String {
    match &req["messages"][0]["content"] {
        Value::String(s) => s.clone(),
        parts => parts.as_array().unwrap().iter().filter_map(|p| p["text"].as_str()).collect(),
    }
}

fn stdout(env: &Env, args: &[&str]) -> String {
    let out = env.run(args);
    assert!(out.status.success(), "{args:?}: {}", text(&out));
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn the_printed_prompt_and_tools_are_what_the_first_request_carries() {
    let env = Env::new("prompt-raw", json!({ "steps": [{ "text": "done" }] }));
    std::fs::write(env.work.join("AGENTS.md"), "# House rules\nRun `make check`.\n").unwrap();
    let raw = stdout(&env, &["prompt", "--raw"]);
    assert!(env.sessions().is_empty(), "looking at the prompt starts no session");
    let listed = stdout(&env, &["prompt", "--tools"]);
    assert!(env.run(&["run", "hi"]).status.success());
    let req = &env.requests()[0];
    assert_eq!(raw, system(req));
    let names = tool_names(req);
    assert!(!names.is_empty() && listed.contains(&format!("{} definitions", names.len())), "{names:?}\n{listed}");
    for n in names {
        assert!(listed.contains(&format!("│ {n}(")), "{n} is sent but not listed:\n{listed}");
    }
    assert!(!listed.contains('\x1b'), "no color codes in a pipe");
}

#[test]
fn a_past_session_shows_its_recorded_prompt_and_what_changed_since() {
    let env = Env::new("prompt-session", json!({ "steps": [{ "text": "done" }] }));
    std::fs::write(env.work.join("AGENTS.md"), "old rule\n").unwrap();
    assert!(env.run(&["run", "hi"]).status.success());
    let id = env.sessions()[0].clone();
    assert_eq!(stdout(&env, &["prompt", "--session", &id, "--raw"]), system(&env.requests()[0]));
    assert!(stdout(&env, &["prompt", "--session", &id, "--diff"]).contains("no change"));
    std::fs::write(env.work.join("AGENTS.md"), "new rule\n").unwrap();
    let diff = stdout(&env, &["prompt", "--session", &id, "--diff"]);
    assert!(diff.contains("-old rule") && diff.contains("+new rule"), "{diff}");
    let page = stdout(&env, &["prompt", "--session", &id]);
    assert!(page.contains("▌ Project instructions") && page.contains("│ old rule"), "{page}");
    // Resuming is not looking: the flag is refused, not ignored.
    let resumed = env.run(&["--resume", &id, "prompt"]);
    assert!(!resumed.status.success() && text(&resumed).contains("--session <id>"), "{}", text(&resumed));
}

#[test]
fn slash_prompt_opens_jumps_and_closes_without_a_request() {
    let env = Env::new("prompt-tui", json!({ "steps": [] }));
    let vars = env.env();
    let command = [construct().display().to_string()];
    let mut d = drive::Driver::spawn(&command, &vars, Some(env.work.to_str().unwrap()), 100, 30).unwrap();
    let mut log = Vec::new();
    let long = budget(8000);
    // The status line's cache figure appears once the session is built.
    let script = format!(
        "wait \"cache 0% · \" {long}\n\
         type /prompt\n\
         key enter\n\
         wait \"▌ Rules\" {long}\n\
         key end\n\
         wait \"Not in this prompt\" {long}\n\
         expect \"no AGENTS.md or CLAUDE.md here\"\n\
         key esc\n\
         gone \"Not in this prompt\" {long}\n"
    );
    if let Err(e) = drive::run_script(&mut d, &script, &mut log) {
        panic!("{e:#}\n{}", String::from_utf8_lossy(&log));
    }
    assert!(env.requests().is_empty());
}
