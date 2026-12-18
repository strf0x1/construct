//! An agent's edit to construct's own config.toml, brokered (#555, ADR 0098):
//! the ordinary `edit` tool hands the file to construct, which applies inert
//! settings, asks once with the diff for what widens access, and refuses
//! what is the user's alone. Each test reads the file, the journal's
//! `operation` rows and the tool result the model got, never the screen alone.

use crate::common::*;
use construct_dev::drive;
use serde_json::{Value, json};
use std::path::PathBuf;

fn config_of(name: &str) -> PathBuf {
    Env::dir_for(name).join("home").join("config.toml")
}

fn ops(env: &Env) -> Vec<Value> {
    env.journal().into_iter().filter(|r| r.ty == "operation").map(|r| r.payload).collect()
}

fn edit(path: &PathBuf, old: &str, new: &str) -> Value {
    json!({ "call": "edit", "args": { "path": path, "old_string": old, "new_string": new } })
}

/// The tool result of the request after the edit (the model's next request).
fn result_after_edit(env: &Env) -> String {
    let reqs = env.requests();
    last_tool_result(&reqs[1])
}

fn headless(env: &Env) {
    let out = env.run(&["run", "--no-learn", "change the settings"]);
    assert!(out.status.success(), "{}", text(&out));
}

fn play(d: &mut drive::Driver, script: &str) {
    let mut log = Vec::new();
    if let Err(e) = drive::run_script(d, script, &mut log) {
        panic!("{e:#}\n{}", String::from_utf8_lossy(&log));
    }
}

fn tui(env: &Env) -> drive::Driver {
    drive::Driver::spawn(&[construct().display().to_string()], &env.env(), Some(env.work.to_str().unwrap()), 120, 40)
        .unwrap()
}

fn quit(d: &mut drive::Driver) {
    let _ = d.send(b"/quit\r");
    d.kill();
}

const BASE: &str = "# my settings\nmodel = \"first-model\" # the one I like\n\n[learn]\nenabled = false\n";

#[test]
fn an_inert_edit_applies_keeps_the_users_comments_and_is_journaled() {
    let name = "config-edit-inert";
    let cfg = config_of(name);
    let env = Env::new(
        name,
        json!({ "steps": [
            edit(&cfg, "first-model", "second-model"),
            { "text": "model changed" }
        ] }),
    );
    env.config(BASE);
    headless(&env);
    let file = std::fs::read_to_string(&cfg).unwrap();
    assert!(file.starts_with("# my settings\nmodel = \"second-model\" # the one I like\n"), "{file}");
    let result = result_after_edit(&env);
    assert!(result.contains("- model: applied (next session)"), "{result}");
    let ops = ops(&env);
    assert_eq!(ops.len(), 1, "{ops:?}");
    assert_eq!(
        (ops[0]["operation"].as_str(), ops[0]["scope"].as_str(), ops[0]["decision"].as_str()),
        (Some("config.edit"), Some("model"), Some("applied"))
    );
}

#[test]
fn a_grant_in_a_headless_run_is_refused_and_nothing_is_written() {
    let name = "config-edit-headless";
    let cfg = config_of(name);
    let server = format!("[mcp.calc]\ncommand = \"{}\"\nargs = [\"mcp-fake\"]\n\n[learn]", dev_bin().display());
    let env = Env::new(name, json!({ "steps": [ edit(&cfg, "[learn]", &server), { "text": "tried" } ] }));
    env.config(BASE);
    headless(&env);
    assert_eq!(std::fs::read_to_string(&cfg).unwrap(), BASE, "nothing was written");
    let result = result_after_edit(&env);
    assert!(result.contains("config.toml unchanged"), "{result}");
    assert!(result.contains("- mcp.calc: refused: it widens access and nobody is here to approve it"), "{result}");
    let ops = ops(&env);
    assert_eq!((ops[0]["scope"].as_str(), ops[0]["decision"].as_str()), (Some("mcp.calc"), Some("refused")));
}

#[test]
fn a_protected_place_is_refused_without_asking() {
    let name = "config-edit-ssh";
    let cfg = config_of(name);
    let env = Env::new(
        name,
        json!({ "steps": [
            edit(&cfg, "[learn]", "[sandbox]\nallow_read = [\"~/.ssh\"]\n\n[learn]"),
            { "text": "tried" }
        ] }),
    );
    env.config(BASE);
    headless(&env);
    assert_eq!(std::fs::read_to_string(&cfg).unwrap(), BASE);
    let result = result_after_edit(&env);
    // Locked, not merely unanswered: the reason is the place, not the absence of a user.
    assert!(result.contains("- sandbox.allow_read: refused: ~/.ssh is or holds a protected place"), "{result}");
    assert!(!result.contains("nobody is here"), "{result}");
    let ops = ops(&env);
    assert_eq!(ops[0]["decision"].as_str(), Some("refused"));
}

#[test]
fn broken_toml_writes_nothing_and_journals_nothing() {
    let name = "config-edit-broken";
    let cfg = config_of(name);
    let env =
        Env::new(name, json!({ "steps": [ edit(&cfg, "model = \"first-model\"", "model = "), { "text": "tried" } ] }));
    env.config(BASE);
    headless(&env);
    assert_eq!(std::fs::read_to_string(&cfg).unwrap(), BASE);
    let result = result_after_edit(&env);
    assert!(result.contains("isn't valid TOML, so nothing was written"), "{result}");
    assert!(ops(&env).is_empty());
}

#[test]
fn the_shell_is_pointed_at_the_edit_tool() {
    let name = "config-edit-shell";
    let cfg = config_of(name);
    let env = Env::new(
        name,
        json!({ "steps": [
            { "call": "shell", "args": { "command": format!("cat {}", cfg.display()) } },
            { "text": "looked" }
        ] }),
    );
    env.config(BASE);
    headless(&env);
    let result = result_after_edit(&env);
    let want = format!("Its settings are in {}: read that file and change it with the edit tool", cfg.display());
    assert!(result.contains(&want), "{result}");
    // And read reaches exactly that file.
    let env = Env::new(
        "config-edit-read",
        json!({ "steps": [ { "call": "read", "args": { "path": config_of("config-edit-read") } }, { "text": "read" } ] }),
    );
    env.config(&format!("{BASE}[mcp.x]\ncommand = \"x\"\nenv = {{ TOKEN = \"t0p-secret\" }}\n"));
    headless(&env);
    let seen = result_after_edit(&env);
    assert!(seen.contains("model = \"first-model\"") && seen.contains("TOKEN = \"<hidden>\""), "{seen}");
    assert!(!seen.contains("t0p-secret"), "{seen}");
}

#[test]
fn an_approved_mcp_server_starts_at_the_next_turn_without_a_second_ask() {
    let name = "config-edit-mcp";
    let cfg = config_of(name);
    let server = format!(
        "[mcp.calc]\ncommand = \"{}\"\nargs = [\"mcp-fake\"]\ndescription = \"calculator\"\n\n[learn]",
        dev_bin().display()
    );
    let env = Env::new(
        name,
        json!({ "steps": [
            edit(&cfg, "[learn]", &server),
            { "text": "server added" },
            { "call": "enable_tools", "args": { "groups": ["mcp:calc"] } },
            { "call": "mcp__calc__add", "args": { "a": 2, "b": 3 } },
            { "text": "sum done" }
        ] }),
    );
    env.config(BASE);
    let mut d = tui(&env);
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {}\ntype add the calculator\nkey enter\nwait \"PERMISSION\" {}\nwait \"config.edit\" {}\nwait \"+ command = \" {}\nsleep 600\ntype y\nwait \"server added\" {}\ntype use it\nkey enter\nwait \"sum done\" {}\n",
            budget(3000),
            budget(8000),
            budget(4000),
            budget(4000),
            budget(8000),
            budget(8000)
        ),
    );
    quit(&mut d);
    let file = std::fs::read_to_string(&cfg).unwrap();
    assert!(file.starts_with("# my settings\n") && file.contains("[mcp.calc]"), "{file}");
    let ops = ops(&env);
    assert_eq!(ops.len(), 1, "one question, never a second mcp.add: {ops:?}");
    assert_eq!(
        (ops[0]["operation"].as_str(), ops[0]["scope"].as_str(), ops[0]["decision"].as_str()),
        (Some("config.edit"), Some("mcp.calc"), Some("approved"))
    );
    let ends: Vec<Value> = env.journal().into_iter().filter(|r| r.ty == "tool_end").map(|r| r.payload).collect();
    assert!(ends.iter().any(|e| e["name"] == "mcp__calc__add" && e["output"] == "5"), "{ends:?}");
    let reqs = env.requests();
    assert!(last_tool_result(&reqs[1]).contains("- mcp.calc: approved"), "{}", last_tool_result(&reqs[1]));
}

#[test]
fn moving_a_providers_url_asks_naming_its_secret_and_a_denial_writes_nothing() {
    let name = "config-edit-secret";
    let cfg = config_of(name);
    let base = format!(
        "{BASE}\n[providers.work]\nbase_url = \"https://work.example/v1\"\napi_key_secret = \"WORK_KEY\"\ndiscover = \"off\"\n"
    );
    let env = Env::new(
        name,
        json!({ "steps": [
            edit(&cfg, "https://work.example/v1", "https://elsewhere.example/v1"),
            { "text": "asked" }
        ] }),
    );
    env.config(&base);
    let mut d = tui(&env);
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {}\ntype move it\nkey enter\nwait \"PERMISSION\" {}\nwait \"sends WORK_KEY to https://elsewhere.example/v1\" {}\nsleep 600\ntype n\nwait \"asked\" {}\n",
            budget(3000),
            budget(8000),
            budget(4000),
            budget(8000)
        ),
    );
    quit(&mut d);
    assert_eq!(std::fs::read_to_string(&cfg).unwrap(), base, "a denial writes nothing");
    let result = result_after_edit(&env);
    assert!(result.contains("- providers.work: denied by user"), "{result}");
    let ops = ops(&env);
    assert_eq!((ops[0]["scope"].as_str(), ops[0]["decision"].as_str()), (Some("providers.work"), Some("denied")));
}
