//! Tool scripts end to end (#417, ADR 0079): a JS tool in
//! `$CONSTRUCT_HOME/scripts/tools/` becomes a routed tool, calls the
//! session's own tools through `ctx.tools` (journaled as `child_tool` rows
//! under the model's call), keeps `ctx.state`, and reloads only at a turn's
//! start, keeping the last version that loaded. Assertions read the requests
//! the model got and the journal.

use crate::common::*;
use construct_dev::drive;
use serde_json::{Value, json};

const CONFIG: &str = "[learn]\nenabled = false\n[tools]\ninitial = [\"scripts\"]\n";

const LINES: &str = r#"
export const meta = {
  description: "Count the lines of a file",
  schema: { type: "object", properties: { path: { type: "string" } }, required: ["path"] },
};
export async function run(args, ctx) {
  const text = await ctx.tools.call("read", { path: args.path });
  const runs = (ctx.state.get("runs") ?? 0) + 1;
  ctx.state.set("runs", runs);
  const callable = ctx.tools.list();
  return {
    lines: text.split("\n").filter((l) => l.includes("item")).length,
    runs,
    canCallItself: callable.includes("lines"),
    canCallRead: callable.includes("read"),
  };
}
"#;

fn script(env: &Env, name: &str, src: &str) {
    let dir = env.home.join("scripts").join("tools");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{name}.js")), src).unwrap();
}

fn rows(env: &Env, ty: &str) -> Vec<Row> {
    env.journal().into_iter().filter(|r| r.ty == ty).collect()
}

fn version(v: &str) -> String {
    format!(
        "export const meta = {{ description: \"Say the version\" }};\nexport function run() {{ return \"{v}\"; }}\n"
    )
}

#[test]
fn a_tool_script_is_a_tool_that_calls_the_sessions_tools() {
    let env = Env::new(
        "script-tool-run",
        json!({ "steps": [
            { "call": "lines", "args": { "path": "notes.txt" } },
            { "call": "lines", "args": { "path": "notes.txt" } },
            { "call": "lines", "args": { "path": "missing.txt" } },
            { "text": "counted" }
        ] }),
    );
    env.config(CONFIG);
    script(&env, "lines", LINES);
    std::fs::write(env.work.join("notes.txt"), "item one\nitem two\nother\nitem three\n").unwrap();
    let out = env.run(&["run", "--json", "--no-learn", "count the items"]);
    assert!(out.status.success(), "{}", text(&out));

    let reqs = env.requests();
    assert_eq!(reqs.len(), 4, "{}", text(&out));
    let tools = &reqs[0]["tools"];
    let def = tools.as_array().unwrap().iter().find(|t| t["function"]["name"] == "lines").expect("lines offered");
    assert_eq!(def["function"]["description"], "Count the lines of a file");
    assert_eq!(def["function"]["parameters"]["required"], json!(["path"]));

    let first: Value = serde_json::from_str(&last_tool_result(&reqs[1])).unwrap();
    assert_eq!(first, json!({ "lines": 3, "runs": 1, "canCallItself": false, "canCallRead": true }));
    let second: Value = serde_json::from_str(&last_tool_result(&reqs[2])).unwrap();
    assert_eq!(second["runs"], 2, "ctx.state kept between runs");
    // A failed child call throws in the script; uncaught, the tool fails.
    let failed = last_tool_result(&reqs[3]);
    assert!(failed.starts_with("Error: tools/lines.js: read:"), "{failed}");

    // Each read is journaled under the model's call it ran inside.
    let children = rows(&env, "child_tool");
    assert_eq!(children.len(), 3, "{children:?}");
    let ends: Vec<Value> = rows(&env, "tool_end").into_iter().map(|r| r.payload).collect();
    assert_eq!(ends.len(), 3);
    for (child, end) in children.iter().zip(&ends) {
        assert_eq!(child.payload["parent"], end["id"]);
        assert_eq!(child.payload["name"], "read");
        assert_eq!(child.payload["id"], format!("{}.1", end["id"].as_str().unwrap()));
    }
    assert_eq!((children[0].payload["ok"].clone(), children[2].payload["ok"].clone()), (json!(true), json!(false)));
    assert!(children[0].payload["output"].as_str().unwrap().contains("item two"));
    // Children are not the model's calls: no tool_start or tool_result of their own.
    assert_eq!(rows(&env, "tool_start").len(), 3);
}

#[test]
fn a_tool_script_reloads_at_a_turn_start_and_keeps_the_last_good_version() {
    let env = Env::new(
        "script-tool-reload",
        json!({ "steps": [
            { "call": "ver", "args": {} }, { "text": "first done" },
            { "call": "ver", "args": {} }, { "text": "second done" },
            { "call": "ver", "args": {} }, { "text": "third done" }
        ] }),
    );
    env.config(CONFIG);
    script(&env, "ver", &version("v1"));
    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        100,
        30,
    )
    .unwrap();
    let play = |d: &mut drive::Driver, s: &str| {
        let mut log = Vec::new();
        if let Err(e) = drive::run_script(d, s, &mut log) {
            panic!("{e:#}\n{}", String::from_utf8_lossy(&log));
        }
    };
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {}\ntype one\nkey enter\nwait \"first done\" {}\n",
            budget(3000),
            budget(8000)
        ),
    );
    // Same process, next turn: the edit is live.
    script(&env, "ver", &version("v2"));
    play(&mut d, &format!("type two\nkey enter\nwait \"second done\" {}\n", budget(8000)));
    // A broken edit: the next turn still runs v2, and says why in a note.
    script(&env, "ver", "export function run( {");
    play(&mut d, &format!("type three\nkey enter\nwait \"third done\" {}\n", budget(8000)));
    d.send(b"/quit\r").unwrap();

    let results: Vec<String> =
        rows(&env, "tool_end").iter().map(|r| r.payload["output"].as_str().unwrap().into()).collect();
    assert_eq!(results, ["v1", "v2", "v2"]);
    let notes: Vec<Value> = rows(&env, "note").into_iter().map(|r| r.payload).collect();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!((notes[0]["class"].as_str(), notes[0]["kind"].as_str()), (Some("script"), Some("reload_failed")));
    assert!(
        notes[0]["detail"].as_str().unwrap().contains("tools/ver.js")
            && notes[0]["detail"].as_str().unwrap().contains("keeping the previous version")
    );
}

/// A project tool the agent proposes, in `.construct/scripts/tools/`.
fn proposed(env: &Env, name: &str, src: &str) {
    let dir = env.work.join(".construct").join("scripts").join("tools");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{name}.js")), src).unwrap();
}

/// Where an approved copy of the project's `name` lands: its kit, in the home.
fn approved(env: &Env, name: &str) -> Vec<std::path::PathBuf> {
    let Ok(kits) = std::fs::read_dir(env.home.join("projects")) else { return vec![] };
    kits.flatten()
        .map(|k| k.path().join("scripts").join("tools").join(format!("{name}.js")))
        .filter(|p| p.exists())
        .collect()
}

#[test]
fn a_proposed_script_nobody_approves_never_runs_and_a_broken_one_is_not_asked_about() {
    let env = Env::new(
        "script-propose-headless",
        json!({ "steps": [
            { "call": "script", "args": { "action": "propose", "name": "ver" } },
            { "call": "script", "args": { "action": "propose", "name": "broken" } },
            { "call": "script", "args": { "action": "list" } },
            { "text": "could not" }
        ] }),
    );
    env.config(CONFIG);
    proposed(&env, "ver", &version("p1"));
    proposed(&env, "broken", "export function run( {");
    let out = env.run(&["run", "--json", "--no-learn", "make a tool"]);
    assert!(out.status.success(), "{}", text(&out));
    let reqs = env.requests();
    let refused = last_tool_result(&reqs[1]);
    assert!(refused.contains("was not approved, so it will not run"), "{refused}");
    let broken = last_tool_result(&reqs[2]);
    assert!(broken.contains("does not load, so nothing was asked"), "{broken}");
    assert!(broken.contains("reference/scripts"), "propose error must point to the scripts reference: {broken}");
    let list = last_tool_result(&reqs[3]);
    assert!(list.contains("ver (.construct/scripts/tools): not approved"), "{list}");
    assert!(approved(&env, "ver").is_empty() && approved(&env, "broken").is_empty());
    // Only the loadable script was put to the user.
    let ops: Vec<Value> = rows(&env, "operation").into_iter().map(|r| r.payload).collect();
    assert_eq!(ops.len(), 1, "{ops:?}");
    assert_eq!(
        (ops[0]["operation"].as_str(), ops[0]["scope"].as_str(), ops[0]["decision"].as_str()),
        (Some("script.approve"), Some("ver"), Some("deny"))
    );
    assert!(ops[0]["detail"].as_str().unwrap().contains("return \"p1\""), "the user is shown the source");
    assert!(!reqs[3]["tools"].as_array().unwrap().iter().any(|t| t["function"]["name"] == "ver"));
}

#[test]
fn an_approved_script_runs_from_the_next_turn_and_a_later_edit_needs_approving_again() {
    let env = Env::new(
        "script-propose-approve",
        json!({ "steps": [
            { "call": "script", "args": { "action": "propose", "name": "ver" } }, { "text": "proposed" },
            { "call": "ver", "args": {} }, { "text": "ran it" }
        ] }),
    );
    env.config(CONFIG);
    proposed(&env, "ver", &version("p1"));
    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        110,
        34,
    )
    .unwrap();
    let play = |d: &mut drive::Driver, s: &str| {
        let mut log = Vec::new();
        if let Err(e) = drive::run_script(d, s, &mut log) {
            panic!("{e:#}\n{}", String::from_utf8_lossy(&log));
        }
    };
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {}\ntype make a tool\nkey enter\nwait \"PERMISSION\" {}\nwait \"Lets a JS tool this project wrote\" {}\nwait \"script.approve (ver)\" {}\nsleep 600\ntype y\nwait \"proposed\" {}\n",
            budget(3000),
            budget(8000),
            budget(8000),
            budget(8000),
            budget(8000)
        ),
    );
    // The agent edits its file after approval: the approved copy still runs.
    proposed(&env, "ver", &version("p2"));
    play(&mut d, &format!("type run it\nkey enter\nwait \"ran it\" {}\n", budget(8000)));
    d.send(b"/quit\r").unwrap();

    let ops: Vec<Value> = rows(&env, "operation").into_iter().map(|r| r.payload).collect();
    assert_eq!((ops.len(), ops[0]["decision"].as_str()), (1, Some("once")), "{ops:?}");
    let copies = approved(&env, "ver");
    assert_eq!(copies.len(), 1, "one approved copy, in the project's kit");
    assert_eq!(std::fs::read_to_string(&copies[0]).unwrap(), version("p1"));
    let results: Vec<String> =
        rows(&env, "tool_end").iter().map(|r| r.payload["output"].as_str().unwrap_or("").into()).collect();
    assert_eq!(results.last().map(String::as_str), Some("p1"), "{results:?}");
    assert!(results[0].contains("joins the scripts group when the next turn starts"), "{results:?}");
}

#[test]
fn learning_a_repeated_sequence_installs_a_project_tool_that_the_next_session_can_call() {
    let source = "export const meta = { description: \"Count lines in a file\", schema: { type: \"object\", properties: { path: { type: \"string\" } }, required: [\"path\"] } };\n\
                  export async function run(args, ctx) { const text = await ctx.tools.call(\"read\", { path: args.path }); return String(text.split(\"\\n\").filter((l) => l.length > 0).length); }\n";
    let proposal = json!({ "scripts": [{ "name": "scan_lines", "source": source, "covers": ["read(path) -> grep(path,pattern)"] }] }).to_string();
    let env = Env::new(
        "learned-script-tool",
        json!({ "steps": [
            { "call": "read", "args": { "path": "a.txt" } },
            { "call": "grep", "args": { "pattern": "item", "path": "a.txt" } },
            { "text": "done one" },
            { "call": "read", "args": { "path": "b.txt" } },
            { "call": "grep", "args": { "pattern": "item", "path": "b.txt" } },
            { "text": "done two" },
            { "call": "read", "args": { "path": "c.txt" } },
            { "call": "grep", "args": { "pattern": "item", "path": "c.txt" } },
            { "text": "done three" },
            { "call": "scan_lines", "args": { "path": "d.txt" } },
            { "text": "done four" }
        ], "side": ["{}", proposal] }),
    );
    // A project is a git repo, so the kit is keyed by the work dir's repo.
    let init = std::process::Command::new("git").args(["init", "-q"]).current_dir(&env.work).status();
    assert!(init.is_ok_and(|s| s.success()), "git init");
    std::fs::write(env.work.join("a.txt"), "item alpha\nbeta\n").unwrap();
    std::fs::write(env.work.join("b.txt"), "item gamma\ndelta\n").unwrap();
    std::fs::write(env.work.join("c.txt"), "item epsilon\nzeta\n").unwrap();
    std::fs::write(env.work.join("d.txt"), "one\ntwo\n").unwrap();
    env.config("[learn]\nstrategy = \"scripts\"\nscript_tools = true\n[tools]\ninitial = [\"scripts\"]\n");

    let out = env.run(&["run", "--no-learn", "one"]);
    assert!(out.status.success(), "{}", text(&out));
    let out = env.run(&["run", "--no-learn", "two"]);
    assert!(out.status.success(), "{}", text(&out));
    let out = env.run(&["run", "--no-learn", "three"]);
    assert!(out.status.success(), "{}", text(&out));
    let sessions = env.sessions();
    assert_eq!(sessions.len(), 3, "{sessions:?}");
    let out = env.run(&["learn", "--session", &sessions[2]]);
    assert!(out.status.success(), "{}", text(&out));

    let kits: Vec<_> = std::fs::read_dir(env.home.join("projects"))
        .unwrap_or_else(|e| panic!("{e}"))
        .flatten()
        .map(|e| e.path())
        .collect();
    let installed: Vec<_> =
        kits.iter().map(|k| k.join("scripts/learned-tools/scan_lines.js")).filter(|p| p.exists()).collect();
    assert_eq!(installed.len(), 1, "the learner installed scan_lines into its project kit");

    let out = env.run(&["run", "--no-learn", "four"]);
    assert!(out.status.success(), "{}", text(&out));
    let reqs = env.requests();
    assert!(reqs.iter().any(|r| tool_names(r).contains(&"scan_lines".to_string())), "scan_lines is offered");
    assert_eq!(last_tool_result(reqs.last().expect("last request")), "2");
    let ends: Vec<Value> = rows(&env, "tool_end").into_iter().map(|r| r.payload).collect();
    let scan = ends.iter().find(|e| e["name"] == "scan_lines").expect("scan_lines tool_end");
    assert_eq!((scan["ok"].clone(), scan["output"].clone()), (json!(true), json!("2")));

    // The covered sequence no longer calls the learner model on the next pass.
    let sessions = env.sessions();
    let before = env.requests().len();
    let out = env.run(&["learn", "--session", sessions.last().expect("session")]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(env.requests().len(), before, "a covered sequence is suppressed");
}
