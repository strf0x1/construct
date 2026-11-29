//! Tool scripts end to end (#417, ADR 0079): a JS tool in
//! `$CONSTRUCT_HOME/scripts/tools/` becomes a routed tool, calls the
//! session's own tools through `ctx.tools` (journaled as `child_tool` rows
//! under the model's call), keeps `ctx.state`, and reloads only at a turn's
//! start, keeping the last version that loaded. Assertions read the requests
//! the model got and the journal.

use crate::common::*;
use construct_dev::drive;
use serde_json::{Value, json};

const CONFIG: &str = "[router]\nmode = \"local\"\n[learn]\nenabled = false\n[tools]\ninitial = [\"scripts\"]\n";

const LINES: &str = r#"
export const meta = {
  description: "Count the lines of a file",
  schema: { type: "object", properties: { path: { type: "string" } }, required: ["path"] },
};
export async function run(args, ctx) {
  const text = ctx.tools.call("read", { path: args.path });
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
