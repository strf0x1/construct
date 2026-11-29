//! Code mode end to end (#267, ADR 0080): with `[tools.codemode] mode =
//! "on"` the model gets `codemode` from the first request; one call runs a
//! program whose tool calls go through the session (sandboxed shell
//! included) and are journaled as `child_tool` rows under it, while only the
//! program's answer reaches the model. Off by default, the first request has
//! no such tool. With `mode = "only"` the model is shown `codemode` alone,
//! the tools as TypeScript signatures in its description, a direct call is
//! refused, and a group switched on stays in the signatures after a resume.
//! Calls a program starts together all run, each announced live as it starts
//! and journaled under its own id when it ends.
//! Assertions read the requests the model got and the journal.

use crate::common::*;
use serde_json::{Value, json};

const CONFIG: &str = "[router]\nmode = \"local\"\n[learn]\nenabled = false\n";

/// Reads a file, runs a command that fails, and answers with a summary: the
/// read's text and the command's output stay out of the model's context.
const PROGRAM: &str = r#"
const notes = await tools.read({ path: "notes.txt" });
const run = await tools.bash({ command: "echo checked; exit 3" });
console.log("ran", 2, "tools");
return { items: notes.split("\n").filter((l) => l.includes("item")).length, failed: run.includes("[exit 3]") };
"#;

fn tool_names(req: &Value) -> Vec<String> {
    req["tools"].as_array().unwrap().iter().map(|t| t["function"]["name"].as_str().unwrap().to_string()).collect()
}

#[test]
fn one_program_runs_the_sessions_tools_and_only_its_answer_reaches_the_model() {
    let env = Env::new(
        "codemode-run",
        json!({ "steps": [ { "call": "codemode", "args": { "code": PROGRAM } }, { "text": "summarised" } ] }),
    );
    env.config(&format!("{CONFIG}[tools.codemode]\nmode = \"on\"\n"));
    std::fs::write(env.work.join("notes.txt"), "item one\nitem two\nother\nitem three\n").unwrap();
    let out = env.run(&["run", "--json", "--no-learn", "count the items"]);
    assert!(out.status.success(), "{}", text(&out));

    let reqs = env.requests();
    assert_eq!(reqs.len(), 2, "{}", text(&out));
    assert!(tool_names(&reqs[0]).contains(&"codemode".to_string()), "{:?}", tool_names(&reqs[0]));
    let result = last_tool_result(&reqs[1]);
    let (answer, printed) = result.split_once("\n\nconsole:\n").unwrap_or_else(|| panic!("{result}"));
    assert_eq!(serde_json::from_str::<Value>(answer).unwrap(), json!({ "items": 3, "failed": true }));
    assert_eq!(printed, "ran 2 tools");
    assert!(!result.contains("item two") && !result.contains("checked"), "children's output stays out: {result}");

    let rows = env.journal();
    let starts: Vec<&Row> = rows.iter().filter(|r| r.ty == "tool_start").collect();
    assert_eq!(starts.len(), 1, "children are not the model's calls");
    let parent = starts[0].payload["id"].as_str().unwrap().to_string();
    let children: Vec<&Value> = rows.iter().filter(|r| r.ty == "child_tool").map(|r| &r.payload).collect();
    let seen: Vec<(&str, &str, bool)> = children
        .iter()
        .map(|c| (c["parent"].as_str().unwrap(), c["name"].as_str().unwrap(), c["ok"].as_bool().unwrap()))
        .collect();
    assert_eq!(seen, [(parent.as_str(), "read", true), (parent.as_str(), "bash", false)]);
    assert_eq!(children[1]["code"], "exit", "the journal keeps the command's failure");
    assert!(children[1]["output"].as_str().unwrap().contains("checked"), "sandboxed shell ran: {:?}", children[1]);
}

#[test]
fn codemode_is_off_by_default() {
    let env = Env::new("codemode-off", json!({ "steps": [ { "text": "hi" } ] }));
    env.config(CONFIG);
    let out = env.run(&["run", "--json", "--no-learn", "hello"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(!tool_names(&env.requests()[0]).contains(&"codemode".to_string()));
}

fn codemode_description(req: &Value) -> String {
    let tools = req["tools"].as_array().unwrap();
    let t = tools.iter().find(|t| t["function"]["name"] == "codemode").unwrap();
    t["function"]["description"].as_str().unwrap().to_string()
}

#[test]
fn only_mode_shows_codemode_alone_and_refuses_a_direct_call() {
    let env = Env::new(
        "codemode-only",
        json!({ "steps": [
            { "call": "read", "args": { "path": "notes.txt" } },
            { "call": "enable_tools", "args": { "groups": ["memory"] } },
            { "call": "codemode", "args": { "code": "return await tools.read({ path: \"notes.txt\" });" } },
            { "text": "read it" },
            { "text": "still here" },
        ] }),
    );
    env.config(&format!("{CONFIG}[tools.codemode]\nmode = \"only\"\n"));
    std::fs::write(env.work.join("notes.txt"), "item one\n").unwrap();
    let out = env.run(&["run", "--json", "--no-learn", "read the notes"]);
    assert!(out.status.success(), "{}", text(&out));
    let id = env.sessions()[0].clone();
    let out = env.run(&["--resume", &id, "run", "--json", "--no-learn", "again"]);
    assert!(out.status.success(), "{}", text(&out));

    let reqs = env.requests();
    assert_eq!(reqs.len(), 5, "{}", text(&out));
    assert_eq!(tool_names(&reqs[0]), ["codemode", "enable_tools"]);
    let first = codemode_description(&reqs[0]);
    assert!(first.contains("```ts\ninterface Tools {") && first.contains("  read(args: {\n"), "{first}");
    assert!(!first.contains("  memory(args"), "memory is not on yet: {first}");
    let refused = last_tool_result(&reqs[1]);
    assert!(refused.contains("read is not called directly") && refused.contains("tools.read("), "{refused}");
    assert!(codemode_description(&reqs[2]).contains("  memory(args"), "switched on, so signed");
    assert!(last_tool_result(&reqs[3]).contains("item one"), "{}", last_tool_result(&reqs[3]));
    assert_eq!(tool_names(&reqs[4]), ["codemode", "enable_tools"], "still code mode alone after the resume");
    assert!(codemode_description(&reqs[4]).contains("  memory(args"), "the resume keeps memory on");

    let rows = env.journal();
    let ends: Vec<&Value> = rows.iter().filter(|r| r.ty == "tool_end").map(|r| &r.payload).collect();
    let direct = ends.iter().find(|e| e["name"] == "read").unwrap();
    assert_eq!((direct["ok"].as_bool(), direct["code"].as_str()), (Some(false), Some("fronted")));
    let child = rows.iter().find(|r| r.ty == "child_tool").unwrap();
    assert_eq!((child.payload["name"].as_str(), child.payload["ok"].as_bool()), (Some("read"), Some(true)));
}

#[test]
fn calls_started_together_all_run_and_settle_on_their_own() {
    let code = r#"
const r = await Promise.allSettled([
  tools.read({ path: "a.txt" }),
  tools.read({ path: "missing.txt" }),
  tools.glob({ pattern: "*.txt" }),
]);
return r.map((x) => x.status);
"#;
    let env = Env::new(
        "codemode-parallel",
        json!({ "steps": [ { "call": "codemode", "args": { "code": code } }, { "text": "done" } ] }),
    );
    env.config(&format!("{CONFIG}[tools.codemode]\nmode = \"on\"\n"));
    std::fs::write(env.work.join("a.txt"), "alpha\n").unwrap();
    let out = env.run(&["run", "--json", "--no-learn", "read them"]);
    assert!(out.status.success(), "{}", text(&out));

    let result = last_tool_result(&env.requests()[1]);
    assert_eq!(serde_json::from_str::<Value>(&result).unwrap(), json!(["fulfilled", "rejected", "fulfilled"]));
    // Each child is announced live as it starts (what the TUI lists under
    // the program's row), and only its end is journaled.
    let started = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|e| e["event"] == "child_tool_start")
        .count();
    assert_eq!(started, 3, "{}", text(&out));
    let rows = env.journal();
    let parent = rows.iter().find(|r| r.ty == "tool_start").unwrap().payload["id"].as_str().unwrap().to_string();
    let mut children: Vec<(String, String, bool)> = rows
        .iter()
        .filter(|r| r.ty == "child_tool")
        .map(|r| {
            let p = &r.payload;
            (p["id"].as_str().unwrap().to_string(), p["name"].as_str().unwrap().to_string(), p["ok"].as_bool().unwrap())
        })
        .collect();
    children.sort();
    assert!(rows.iter().all(|r| r.ty != "child_tool_start"), "a start is live only");
    let want: Vec<(String, String, bool)> = [("1", "read", true), ("2", "read", false), ("3", "glob", true)]
        .iter()
        .map(|(n, name, ok)| (format!("{parent}.{n}"), name.to_string(), *ok))
        .collect();
    assert_eq!(children, want, "ids follow the order asked, whatever order they ended in");
}
