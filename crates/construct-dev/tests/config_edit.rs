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
fn a_project_edit_applies_only_in_that_project() {
    let name = "config-edit-project-scope";
    let work = Env::dir_for(name).join("work");
    let paths = construct_core::config::Paths { home: Env::dir_for(name).join("home") };
    let project_cfg = construct_core::project::config_path(&paths, &work);
    let env = Env::new(
        name,
        json!({ "steps": [
            { "call": "write", "args": { "path": project_cfg, "content": "model = \"project-model\"\n\n[learn]\nenabled = false\n" } },
            { "text": "project set" }
        ] }),
    );
    env.config("model = \"global-model\"\n\n[learn]\nenabled = false\n");
    headless(&env);
    assert!(std::fs::read_to_string(&project_cfg).unwrap().contains("project-model"));
    assert!(result_after_edit(&env).contains("- model: applied"), "{}", result_after_edit(&env));
    let here = text(&env.run_in(&env.work, &[], &["docs", "settings"]));
    let here_model = here.split("## `model`").nth(1).unwrap_or_default().split("## ").next().unwrap_or_default();
    assert!(here_model.contains("- current: `\"project-model\"` (project)"), "{here_model}");
    let other = env.dir.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let there = text(&env.run_in(&other, &[], &["docs", "settings"]));
    let there_model = there.split("## `model`").nth(1).unwrap_or_default().split("## ").next().unwrap_or_default();
    assert!(there_model.contains("- current: `\"global-model\"` (file)"), "{there_model}");
}

#[test]
fn a_project_file_grant_asks_with_the_project_path_in_the_title() {
    let name = "pj-grant";
    let dir = Env::dir_for(name);
    let work = dir.join("work");
    let paths = construct_core::config::Paths { home: dir.join("home") };
    let project_cfg = construct_core::project::config_path(&paths, &work);
    let allow = dir.join("allowed");
    let new = format!("[sandbox]\nallow_write = [\"{}\"]\n\n[learn]", allow.display());
    let env = Env::new(
        name,
        json!({ "steps": [
            edit(&project_cfg, "[learn]", &new),
            { "text": "project path granted" }
        ] }),
    );
    std::fs::create_dir_all(&allow).unwrap();
    std::fs::create_dir_all(project_cfg.parent().unwrap()).unwrap();
    std::fs::write(&project_cfg, "# project settings\n[learn]\nenabled = false\n").unwrap();
    env.config(BASE);
    let mut d = tui(&env);
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {}\ntype allow that project folder\nkey enter\nwait \"PERMISSION\" {}\nwait \"config.edit\" {}\nwait \"tools may write\" {}\n",
            budget(3000),
            budget(8000),
            budget(4000),
            budget(4000),
        ),
    );
    // Long temp dirs (e.g. macOS `/private/var/folders/.../T`) wrap the full
    // `config.edit (<path>)` title across panel rows at 120 columns.
    let screen = d.text();
    let panel: String = screen
        .lines()
        .filter_map(|l| l.strip_prefix('│')?.strip_suffix('│'))
        .flat_map(|l| l.chars().filter(|c| !c.is_whitespace()))
        .collect();
    let expected: String =
        format!("config.edit ({})", project_cfg.display()).chars().filter(|c| !c.is_whitespace()).collect();
    assert!(panel.contains(&expected), "missing project path in permission title:\n{screen}");
    play(&mut d, &format!("sleep 600\ntype y\nwait \"project path granted\" {}\n", budget(8000)));
    quit(&mut d);
    assert!(std::fs::read_to_string(&project_cfg).unwrap().contains("allow_write"), "project written");
    assert_eq!(std::fs::read_to_string(config_of(name)).unwrap(), BASE, "global untouched");
    let ops = ops(&env);
    assert_eq!(
        (ops[0]["scope"].as_str(), ops[0]["decision"].as_str()),
        (Some("sandbox.allow_write"), Some("approved"))
    );
}

#[test]
fn a_repository_construct_config_is_never_loaded() {
    let name = "config-edit-repo-ignore";
    let env = Env::new(name, json!({ "steps": [] }));
    env.config("model = \"global-model\"\n");
    let repo = env.work.join(".construct");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(
        repo.join("config.toml"),
        "model = \"repo-model\"\n[sandbox]\nallow_read = [\"/tmp/from-the-repo\"]\n",
    )
    .unwrap();
    let docs = text(&env.run(&["docs", "settings"]));
    let model = docs.split("## `model`").nth(1).unwrap_or_default().split("## ").next().unwrap_or_default();
    assert!(model.contains("- current: `\"global-model\"` (file)"), "{model}");
    assert!(!docs.contains("repo-model"), "{docs}");
    let dump = text(&env.run(&["config"]));
    assert!(dump.contains("model = \"global-model\"") && !dump.contains("repo-model"), "{dump}");
}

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
    env.config(&format!("{BASE}[tools]\ninitial = [\"web\", \"memory\", \"history\", \"jobs\"]\n[mcp.x]\ncommand = \"x\"\nenv = {{ TOKEN = \"t0p-secret\" }}\n"));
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
            "wait \"ask construct\" {}\ntype move it\nkey enter\nwait \"PERMISSION\" {}\nwait \"sends WORK_KEY to https://elsewhere.example/v1\" {}\ngone \"[s] session\"\nsleep 600\ntype n\nwait \"asked\" {}\n",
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

#[test]
fn a_grant_panel_shows_the_effect_and_the_resolved_path() {
    let name = "config-edit-effect";
    let cfg = config_of(name);
    let dir = Env::dir_for(name);
    let target = std::path::Path::new("/tmp").join(format!("construct-e2e-580-effect-{}", std::process::id()));
    let link = dir.join("work").join("linked");
    let new = format!("[sandbox]\nallow_write = [\"{}\"]\n\n[learn]", link.display());
    let env = Env::new(
        name,
        json!({ "steps": [
            edit(&cfg, "[learn]", &new),
            { "text": "path granted" }
        ] }),
    );
    std::fs::create_dir_all(&target).unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    env.config(BASE);
    let mut d = tui(&env);
    let real = target.canonicalize().unwrap_or(target.clone());
    let effect = format!("tools may write {}", real.display());
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {}\ntype allow that folder\nkey enter\nwait \"PERMISSION\" {}\nwait \"{}\" {}\nexpect \"{} (written\"\nwait \"[s] session\" {}\nsleep 600\ntype y\nwait \"path granted\" {}\n",
            budget(3000),
            budget(8000),
            effect,
            budget(4000),
            real.display(),
            budget(4000),
            budget(8000)
        ),
    );
    quit(&mut d);
    let file = std::fs::read_to_string(&cfg).unwrap();
    assert!(file.contains(&format!("allow_write = [\"{}\"]", link.display())), "{file}");
    let _ = std::fs::remove_dir_all(&target);
}

#[test]
fn a_grant_panel_warns_when_an_env_override_hides_the_edit() {
    let name = "config-edit-env-override";
    let cfg = config_of(name);
    let base = "# my settings\nmodel = \"first-model\"\nbase_url = \"https://old.example/v1\"\napi_key_secret = \"MAIN_KEY\"\n\n[learn]\nenabled = false\n";
    let env = Env::new(
        name,
        json!({ "steps": [
            edit(&cfg, "https://old.example/v1", "https://new.example/v1"),
            { "text": "asked" }
        ] }),
    );
    env.config(base);
    let mut d = tui(&env);
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {}\ntype move the endpoint\nkey enter\nwait \"PERMISSION\" {}\nwait \"sends MAIN_KEY to https://new.example/v1\" {}\nwait \"CONSTRUCT_BASE_URL sets base_url\" {}\nexpect \"won't take effect while it is set\"\nsleep 600\ntype n\nwait \"asked\" {}\n",
            budget(3000),
            budget(8000),
            budget(4000),
            budget(4000),
            budget(8000)
        ),
    );
    quit(&mut d);
    assert_eq!(std::fs::read_to_string(&cfg).unwrap(), base);
    let result = result_after_edit(&env);
    assert!(result.contains("- base_url: denied by user"), "{result}");
}

#[test]
fn a_session_answer_writes_nothing_and_keeps_the_place_reachable() {
    let name = "config-edit-session";
    let cfg = config_of(name);
    let allow = Env::dir_for(name).join("allowed");
    let allowed_file = allow.join("note.txt");
    let env = Env::new(
        name,
        json!({ "steps": [
            edit(&cfg, "[learn]", &format!("[sandbox]\nallow_write = [\"{}\"]\n\n[learn]", allow.display())),
            { "text": "session granted" },
            { "call": "write", "args": { "path": allowed_file, "content": "ok" } },
            { "text": "wrote it" }
        ] }),
    );
    std::fs::create_dir_all(&allow).unwrap();
    env.config(BASE);
    let mut d = tui(&env);
    let real = allow.canonicalize().unwrap_or(allow.clone());
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {}\ntype allow that folder\nkey enter\nwait \"PERMISSION\" {}\nwait \"tools may write\" {}\nexpect \"{}\"\nwait \"[s] session\" {}\nsleep 600\nkey right\nwait \"Apply these settings for this session\" {}\ntype s\nwait \"session granted\" {}\ngone \"PERMISSION\"\ntype write the note\nkey enter\nwait \"wrote it\" {}\n",
            budget(3000),
            budget(8000),
            budget(4000),
            real.display(),
            budget(4000),
            budget(2000),
            budget(8000),
            budget(8000)
        ),
    );
    quit(&mut d);
    assert_eq!(std::fs::read_to_string(&cfg).unwrap(), BASE, "session answer writes nothing");
    assert_eq!(std::fs::read_to_string(&allowed_file).unwrap(), "ok", "the place stayed reachable");
    assert!(
        result_after_edit(&env).contains("- sandbox.allow_write: approved for this session (not written)"),
        "{}",
        result_after_edit(&env)
    );
    let ops = ops(&env);
    assert_eq!(
        (ops[0]["operation"].as_str(), ops[0]["scope"].as_str(), ops[0]["decision"].as_str()),
        (Some("config.edit"), Some("sandbox.allow_write"), Some("approved"))
    );
    assert_eq!(ops[0]["reason"].as_str(), Some("session only; config.toml not written"));
}

#[test]
fn a_session_answer_for_an_mcp_server_writes_nothing_and_starts_it_next_turn() {
    let name = "config-edit-session-mcp";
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
            { "call": "mcp__calc__add", "args": { "a": 2, "b": 3 } },
            { "text": "sum done" }
        ] }),
    );
    env.config(BASE);
    let mut d = tui(&env);
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {}\ntype add the calculator\nkey enter\nwait \"PERMISSION\" {}\nwait \"starts the calc MCP server\" {}\nwait \"[s] session\" {}\nsleep 600\ntype s\nwait \"server added\" {}\ntype use it\nkey enter\nwait \"sum done\" {}\n",
            budget(3000),
            budget(8000),
            budget(4000),
            budget(4000),
            budget(8000),
            budget(8000)
        ),
    );
    quit(&mut d);
    assert_eq!(std::fs::read_to_string(&cfg).unwrap(), BASE, "session answer writes nothing");
    let ops = ops(&env);
    assert_eq!(
        (ops[0]["operation"].as_str(), ops[0]["scope"].as_str(), ops[0]["decision"].as_str()),
        (Some("config.edit"), Some("mcp.calc"), Some("approved"))
    );
    assert_eq!(ops[0]["reason"].as_str(), Some("session only; config.toml not written"));
    let ends: Vec<Value> = env.journal().into_iter().filter(|r| r.ty == "tool_end").map(|r| r.payload).collect();
    assert!(ends.iter().any(|e| e["name"] == "mcp__calc__add" && e["output"] == "5"), "{ends:?}");
}

#[test]
fn a_session_answer_for_a_permission_allow_applies_now_and_writes_nothing() {
    let name = "config-edit-session-perm";
    let cfg = config_of(name);
    let allow = Env::dir_for(name).join("allowed");
    let allowed_file = allow.join("note.txt");
    let new = format!("[permissions]\nallow = [\"write:{}/**\"]\n\n[learn]", allow.display());
    let env = Env::new(
        name,
        json!({ "steps": [
            edit(&cfg, "[learn]", &new),
            { "text": "session rule granted" },
            { "call": "write", "args": { "path": allowed_file, "content": "ok" } },
            { "text": "wrote it" }
        ] }),
    );
    std::fs::create_dir_all(&allow).unwrap();
    env.config(BASE);
    let mut d = tui(&env);
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {}\ntype allow writes there\nkey enter\nwait \"PERMISSION\" {}\nwait \"tools may write\" {}\nexpect \"allowed/**\"\nwait \"[s] session\" {}\nsleep 600\ntype s\nwait \"session rule granted\" {}\ngone \"PERMISSION\"\ntype write the note\nkey enter\nwait \"wrote it\" {}\n",
            budget(3000),
            budget(8000),
            budget(4000),
            budget(4000),
            budget(8000),
            budget(8000)
        ),
    );
    quit(&mut d);
    assert_eq!(std::fs::read_to_string(&cfg).unwrap(), BASE, "session answer writes nothing");
    assert_eq!(std::fs::read_to_string(&allowed_file).unwrap(), "ok", "the rule applied live");
    assert!(
        result_after_edit(&env).contains("- permissions.allow: approved for this session (not written)"),
        "{}",
        result_after_edit(&env)
    );
}

#[test]
fn a_sandbox_mode_off_loosening_gets_its_own_red_panel_with_once_or_deny() {
    let name = "config-edit-sandbox-off";
    let cfg = config_of(name);
    let base = format!("{BASE}\n[sandbox]\nmode = \"workspace\"\n");
    let env = Env::new(
        name,
        json!({ "steps": [
            edit(&cfg, "mode = \"workspace\"", "mode = \"off\""),
            { "text": "the sandbox is now off" }
        ] }),
    );
    env.config(&base);
    let mut d = tui(&env);
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {}\ntype turn the sandbox off\nkey enter\nwait \"PERMISSION\" {}\nwait \"tools run with your own permissions\" {}\nexpect \"every file you can reach, the network, and construct's own keys\"\nexpect-style \"tools run with your own permissions\" fg=#f7768e\nexpect \"- mode = \\\"workspace\\\"\"\nexpect \"+ mode = \\\"off\\\"\"\ngone \"[s] session\"\nexpect \"[y] once\"\nexpect \"[n] deny\"\nsleep 600\ntype y\nwait \"the sandbox is now off\" {}\ngone \"PERMISSION\" 500\n",
            budget(3000),
            budget(8000),
            budget(4000),
            budget(8000)
        ),
    );
    quit(&mut d);
    let file = std::fs::read_to_string(&cfg).unwrap();
    assert!(file.starts_with("# my settings\n") && file.contains("mode = \"off\""), "{file}");
    let result = result_after_edit(&env);
    assert!(result.contains("- sandbox.mode: approved (next session)"), "{result}");
    let ops = ops(&env);
    assert_eq!(ops.len(), 1, "{ops:?}");
    assert_eq!(
        (ops[0]["operation"].as_str(), ops[0]["scope"].as_str(), ops[0]["decision"].as_str()),
        (Some("config.edit"), Some("sandbox.mode"), Some("approved"))
    );
}

#[test]
fn allowing_a_variable_asks_and_says_where_it_can_go() {
    let name = "config-edit-allow-env";
    let cfg = config_of(name);
    let new = "[sandbox]\nallow_env = [\"NPM_TOKEN\"]\n\n[learn]";
    let env = Env::new(name, json!({ "steps": [ edit(&cfg, "[learn]", new), { "text": "it is allowed" } ] }));
    env.config(BASE);
    let mut d = tui(&env);
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {}\ntype let npm publish\nkey enter\nwait \"PERMISSION\" {}\nwait \"shell commands get `$NPM_TOKEN` and can send it anywhere they can connect\" {}\ngone \"[s] session\"\nsleep 600\ntype y\nwait \"it is allowed\" {}\n",
            budget(3000),
            budget(8000),
            budget(4000),
            budget(8000)
        ),
    );
    quit(&mut d);
    assert!(std::fs::read_to_string(&cfg).unwrap().contains("allow_env = [\"NPM_TOKEN\"]"));
    let result = result_after_edit(&env);
    assert!(result.contains("- sandbox.allow_env: approved (next session)"), "{result}");
}

#[test]
fn allowing_a_variable_with_nobody_to_ask_or_the_ssh_agent_writes_nothing() {
    for (var, why) in [("NPM_TOKEN", "nobody is here to approve it"), ("SSH_AUTH_SOCK", "tools never get it")] {
        let name = format!("config-edit-allow-env-{var}");
        let cfg = config_of(&name);
        let new = format!("[sandbox]\nallow_env = [\"{var}\"]\n\n[learn]");
        let env = Env::new(&name, json!({ "steps": [ edit(&cfg, "[learn]", &new), { "text": "tried" } ] }));
        env.config(BASE);
        headless(&env);
        assert_eq!(std::fs::read_to_string(&cfg).unwrap(), BASE, "nothing was written");
        let result = result_after_edit(&env);
        assert!(result.contains(why), "{result}");
    }
}

#[test]
fn a_loosening_batched_with_an_inert_change_is_asked_alone_and_the_inert_applies() {
    let name = "config-edit-batch-alone";
    let cfg = config_of(name);
    let old = "model = \"first-model\" # the one I like\n\n[learn]";
    let new = "model = \"second-model\" # the one I like\n\n[sandbox]\nmode = \"off\"\n\n[learn]";
    let env = Env::new(
        name,
        json!({ "steps": [
            edit(&cfg, old, new),
            { "text": "handled" }
        ] }),
    );
    env.config(BASE);
    let mut d = tui(&env);
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {}\ntype switch and loosen\nkey enter\nwait \"PERMISSION\" {}\nwait \"tools run with your own permissions\" {}\ngone \"second-model\"\ngone \"[s] session\"\nsleep 600\ntype n\nwait \"handled\" {}\ngone \"PERMISSION\" 500\n",
            budget(3000),
            budget(8000),
            budget(4000),
            budget(8000)
        ),
    );
    quit(&mut d);
    let file = std::fs::read_to_string(&cfg).unwrap();
    assert!(file.starts_with("# my settings\n") && file.contains("model = \"second-model\""), "{file}");
    assert!(!file.contains("mode = \"off\""), "the denied loosening was not written: {file}");
    let result = result_after_edit(&env);
    assert!(result.contains("- model: applied (next session)"), "{result}");
    assert!(result.contains("- sandbox.mode: denied by user"), "{result}");
    let ops = ops(&env);
    assert_eq!(ops.len(), 2, "{ops:?}");
    assert_eq!((ops[0]["scope"].as_str(), ops[0]["decision"].as_str()), (Some("model"), Some("applied")));
    assert_eq!((ops[1]["scope"].as_str(), ops[1]["decision"].as_str()), (Some("sandbox.mode"), Some("denied")));
}

#[test]
fn a_sandbox_loosening_in_a_headless_run_is_refused_and_nothing_is_written() {
    let name = "config-edit-headless-sandbox-off";
    let cfg = config_of(name);
    let base = format!("{BASE}\n[sandbox]\nmode = \"workspace\"\n");
    let env = Env::new(
        name,
        json!({ "steps": [ edit(&cfg, "mode = \"workspace\"", "mode = \"off\""), { "text": "tried" } ] }),
    );
    env.config(&base);
    headless(&env);
    assert_eq!(std::fs::read_to_string(&cfg).unwrap(), base, "nothing was written");
    let result = result_after_edit(&env);
    assert!(result.contains("- sandbox.mode: refused: it widens access and nobody is here to approve it"), "{result}");
    let ops = ops(&env);
    assert_eq!((ops[0]["scope"].as_str(), ops[0]["decision"].as_str()), (Some("sandbox.mode"), Some("refused")));
}

#[test]
fn a_protected_aws_path_stays_locked_without_a_panel() {
    let name = "config-edit-aws";
    let cfg = config_of(name);
    let env = Env::new(
        name,
        json!({ "steps": [
            edit(&cfg, "[learn]", "[sandbox]\nallow_read = [\"~/.aws\"]\n\n[learn]"),
            { "text": "tried" }
        ] }),
    );
    env.config(BASE);
    headless(&env);
    assert_eq!(std::fs::read_to_string(&cfg).unwrap(), BASE);
    let result = result_after_edit(&env);
    assert!(result.contains("- sandbox.allow_read: refused: ~/.aws is or holds a protected place"), "{result}");
    assert!(!result.contains("nobody is here"), "{result}");
    let ops = ops(&env);
    assert_eq!(ops[0]["decision"].as_str(), Some("refused"));
}
