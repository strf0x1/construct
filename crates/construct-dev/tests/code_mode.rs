//! Code mode end to end (#267, ADR 0080): with `[tools.codemode] mode =
//! "on"` the model gets `codemode` from the first request; one call runs a
//! program whose tool calls go through the session (sandboxed shell
//! included) and are journaled as `child_tool` rows under it, while only the
//! program's answer reaches the model. Off by default, the first request has
//! no such tool. Assertions read the requests the model got and the journal.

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
