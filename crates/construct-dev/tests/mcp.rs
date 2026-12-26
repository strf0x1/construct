//! MCP write backpressure through the real agent and a sandboxed server.
//! A process deadline catches a blocked pipe without hanging the test suite;
//! a second call proves that a damaged connection is replaced.

use crate::common::*;
use construct_dev::drive;
use serde_json::json;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn a_blocked_request_write_times_out_and_the_next_call_restarts_the_server() {
    // Exceed pipe buffers without exceeding the mock's 2 MiB request limit
    // when the assistant's arguments are echoed on the next model request.
    let payload = "x".repeat(1536 * 1024);
    let env = Env::new(
        "mcp-blocked-write",
        json!({ "steps": [
            { "call": "mcp__blocked__echo", "args": { "text": payload } },
            { "call": "mcp__blocked__echo", "args": { "text": "back after write timeout" } },
            { "text": "done" }
        ] }),
    );
    env.config(&format!(
        "context_window = 4000000\n[mcp.blocked]\ncommand = \"{}\"\nargs = [\"mcp-fake\", \"--stall-stdin-once\", \"stalled\"]\ntimeout = 1\n",
        dev_bin().display()
    ));
    let mut command = Command::new(construct());
    command
        .args(["run", "--no-learn", "use blocked"])
        .current_dir(&env.work)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for (key, value) in env.env() {
        if value.is_empty() {
            command.env_remove(key);
        } else {
            command.env(key, value);
        }
    }
    let mut child = Running(command.spawn().unwrap());
    let deadline = Instant::now() + Duration::from_millis(budget(10_000));
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            let errors: Vec<_> = env.journal().into_iter().filter(|r| r.ty == "error").map(|r| r.payload).collect();
            assert!(status.success(), "MCP timeout/recovery failed the turn: {status}; {errors:?}");
            break;
        }
        assert!(Instant::now() < deadline, "MCP request write ignored its 1s timeout");
        std::thread::sleep(Duration::from_millis(15));
    }

    assert!(env.work.join("stalled").exists(), "the server never reached the blocked-stdin state");
    let rows = env.journal();
    let ends: Vec<_> = rows.iter().filter(|r| r.ty == "tool_end").map(|r| &r.payload).collect();
    assert_eq!(ends.len(), 2, "both the blocked call and its replacement must finish");
    assert_eq!(ends[0]["ok"], false);
    let error = ends[0]["output"].as_str().unwrap();
    assert!(error.contains("write") && error.contains("timed out after 1s"), "{error}");
    assert_eq!(ends[1]["ok"], true, "{}", ends[1]);
    assert_eq!(ends[1]["output"], "back after write timeout");
    let requests = env.requests();
    assert_eq!(requests.len(), 3);
    assert!(last_tool_result(&requests[1]).contains("timed out after 1s"));
    assert_eq!(last_tool_result(&requests[2]), "back after write timeout");
}

// ------------------------------------------------------- mcp hot reload (#143)

fn play(d: &mut drive::Driver, script: &str) {
    let mut log = Vec::new();
    if let Err(e) = drive::run_script(d, script, &mut log) {
        panic!("{e:#}\n{}", String::from_utf8_lossy(&log));
    }
}

fn rows(env: &Env, ty: &str) -> Vec<Row> {
    env.journal().into_iter().filter(|r| r.ty == ty).collect()
}

fn calc_config(args: &str) -> String {
    format!(
        "[learn]\nenabled = false\n[tools]\ninitial = [\"web\", \"memory\", \"history\", \"jobs\"]\n[mcp.calc]\ncommand = \"{}\"\nargs = [{args}]\ndescription = \"calculator\"\n",
        dev_bin().display()
    )
}

fn tui(env: &Env, width: u16) -> drive::Driver {
    drive::Driver::spawn(&[construct().display().to_string()], &env.env(), Some(env.work.to_str().unwrap()), width, 34)
        .unwrap()
}

fn quit(d: &mut drive::Driver) {
    let _ = d.send(b"/quit\r");
    d.kill();
}

fn enable_description(request: &serde_json::Value) -> String {
    request["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|t| t["function"]["name"] == "enable_tools")
        .and_then(|t| t["function"]["description"].as_str())
        .unwrap_or("")
        .to_string()
}

#[test]
fn a_hot_added_mcp_server_asks_then_joins_the_next_turn() {
    let env = Env::new(
        "mcp-hot-add",
        json!({ "steps": [
            { "text": "first done" },
            { "call": "enable_tools", "args": { "groups": ["mcp:calc"] } },
            { "call": "mcp__calc__add", "args": { "a": 2, "b": 3 } },
            { "text": "hot load complete" }
        ] }),
    );
    env.config("[learn]\nenabled = false\n[tools]\ninitial = [\"web\", \"memory\", \"history\", \"jobs\"]\n");
    let mut d = tui(&env, 130);
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {}\ntype one\nkey enter\nwait \"first done\" {}\n",
            budget(3000),
            budget(8000)
        ),
    );
    env.config(&calc_config("\"mcp-fake\""));
    play(
        &mut d,
        &format!(
            "type two\nkey enter\nwait \"PERMISSION\" {}\nwait \"mcp.add (calc)\" {}\nwait \"calculator\" {}\nsleep 600\ntype y\nwait \"hot load complete\" {}\nwait \"● calc 2t\" {}\n",
            budget(8000),
            budget(8000),
            budget(8000),
            budget(8000),
            budget(4000)
        ),
    );
    quit(&mut d);

    let reqs = env.requests();
    assert_eq!(reqs.len(), 4, "turn one + enable + call + final");
    assert!(!enable_description(&reqs[0]).contains("mcp:calc"), "not offered before it was added");
    assert!(enable_description(&reqs[1]).contains("mcp:calc"), "offered on the next turn: {}", reqs[1]);
    assert!(!tool_names(&reqs[1]).iter().any(|n| n.starts_with("mcp__")), "hidden until the group is enabled");
    assert!(tool_names(&reqs[2]).contains(&"mcp__calc__add".to_string()), "enabled tool reached the next step");
    let ends: Vec<serde_json::Value> = rows(&env, "tool_end").into_iter().map(|r| r.payload).collect();
    assert!(ends.iter().any(|e| e["name"] == "mcp__calc__add" && e["output"] == "5"), "{ends:?}");
    let ops: Vec<serde_json::Value> = rows(&env, "operation").into_iter().map(|r| r.payload).collect();
    assert_eq!(ops.len(), 1, "{ops:?}");
    assert_eq!(
        (ops[0]["operation"].as_str(), ops[0]["scope"].as_str(), ops[0]["decision"].as_str()),
        (Some("mcp.add"), Some("calc"), Some("once"))
    );
    let detail = ops[0]["detail"].as_str().unwrap();
    assert!(detail.contains("[mcp.calc]") && detail.contains("mcp-fake"), "{}", detail);
}

#[test]
fn a_denied_hot_added_mcp_server_asks_once_and_never_reaches_the_model() {
    let env = Env::new(
        "mcp-hot-deny",
        json!({ "steps": [
            { "text": "first done" },
            { "call": "mcp__calc__add", "args": { "a": 2, "b": 3 } },
            { "text": "denied run complete" }
        ] }),
    );
    env.config("[learn]\nenabled = false\n[tools]\ninitial = [\"web\", \"memory\", \"history\", \"jobs\"]\n");
    let mut d = tui(&env, 100);
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {}\ntype one\nkey enter\nwait \"first done\" {}\n",
            budget(3000),
            budget(8000)
        ),
    );
    env.config(&calc_config("\"mcp-fake\""));
    play(
        &mut d,
        &format!(
            "type two\nkey enter\nwait \"PERMISSION\" {}\nwait \"mcp.add (calc)\" {}\nsleep 600\ntype n\nwait \"denied run complete\" {}\n",
            budget(8000),
            budget(8000),
            budget(8000)
        ),
    );
    quit(&mut d);

    let reqs = env.requests();
    assert_eq!(reqs.len(), 3);
    assert!(!enable_description(&reqs[1]).contains("mcp:calc"), "denied server not offered");
    let refused = last_tool_result(&reqs[2]);
    assert!(refused.contains("unknown tool mcp__calc__add"), "{refused}");
    let ops: Vec<serde_json::Value> = rows(&env, "operation").into_iter().map(|r| r.payload).collect();
    assert_eq!(
        (ops[0]["operation"].as_str(), ops[0]["scope"].as_str(), ops[0]["decision"].as_str()),
        (Some("mcp.add"), Some("calc"), Some("deny"))
    );
}

#[test]
fn a_broken_mcp_config_keeps_the_last_known_good_server_and_notes_once() {
    let env = Env::new(
        "mcp-hot-broken-config",
        json!({ "steps": [
            { "call": "mcp__calc__add", "args": { "a": 2, "b": 3 } },
            { "text": "v1 done" },
            { "call": "mcp__calc__add", "args": { "a": 4, "b": 5 } },
            { "text": "broken config kept old" },
            { "call": "mcp__calc__add", "args": { "a": 6, "b": 7 } },
            { "text": "still kept old" }
        ] }),
    );
    env.config(&calc_config("\"mcp-fake\""));
    let mut d = tui(&env, 100);
    play(
        &mut d,
        &format!("wait \"ask construct\" {}\ntype one\nkey enter\nwait \"v1 done\" {}\n", budget(3000), budget(8000)),
    );
    env.config("[learn]\nenabled = false\n[mcp.calc\ncommand = \"broken\"\n");
    play(
        &mut d,
        &format!(
            "type two\nkey enter\nwait \"broken config kept old\" {}\ntype three\nkey enter\nwait \"still kept old\" {}\n",
            budget(8000),
            budget(8000)
        ),
    );
    quit(&mut d);

    let ends: Vec<serde_json::Value> = rows(&env, "tool_end").into_iter().map(|r| r.payload).collect();
    let results: Vec<&str> =
        ends.iter().filter(|e| e["name"] == "mcp__calc__add").filter_map(|e| e["output"].as_str()).collect();
    assert_eq!(results, ["5", "9", "13"], "{ends:?}");
    let notes: Vec<serde_json::Value> =
        rows(&env, "note").into_iter().map(|r| r.payload).filter(|p| p["class"] == "mcp").collect();
    assert_eq!(notes.len(), 1, "the same broken config is reported once: {notes:?}");
    assert_eq!((notes[0]["class"].as_str(), notes[0]["kind"].as_str()), (Some("mcp"), Some("reload_failed")));
    let detail = notes[0]["detail"].as_str().unwrap();
    assert!(detail.contains("keeping the previous servers"), "{detail}");
}

#[test]
fn an_mcp_edit_that_fails_to_start_asks_then_keeps_the_previous_server_until_fixed() {
    let env = Env::new(
        "mcp-hot-edit-fail",
        json!({ "steps": [
            { "call": "mcp__calc__add", "args": { "a": 2, "b": 3 } },
            { "text": "v1 done" },
            { "call": "mcp__calc__add", "args": { "a": 4, "b": 5 } },
            { "text": "old still works" },
            { "call": "mcp__calc__probe_read", "args": { "path": "in.txt" } },
            { "text": "new tools are live" }
        ] }),
    );
    env.config(&calc_config("\"mcp-fake\""));
    std::fs::write(env.work.join("in.txt"), "inside").unwrap();
    let mut d = tui(&env, 130);
    play(
        &mut d,
        &format!("wait \"ask construct\" {}\ntype one\nkey enter\nwait \"v1 done\" {}\n", budget(3000), budget(8000)),
    );
    env.config(&calc_config("\"mcp-fake\", \"--fail-start\""));
    play(
        &mut d,
        &format!(
            "type two\nkey enter\nwait \"PERMISSION\" {}\nwait \"mcp.reload (calc)\" {}\nsleep 600\ntype y\nwait \"old still works\" {}\nwait \"✗ calc error\" {}\n",
            budget(8000),
            budget(8000),
            budget(8000),
            budget(8000)
        ),
    );
    env.config(&calc_config("\"mcp-fake\", \"--probes\""));
    play(
        &mut d,
        &format!(
            "type three\nkey enter\nwait \"PERMISSION\" {}\nwait \"mcp.reload (calc)\" {}\nsleep 600\ntype y\nwait \"new tools are live\" {}\n",
            budget(8000),
            budget(8000),
            budget(8000)
        ),
    );
    quit(&mut d);

    let ends: Vec<serde_json::Value> = rows(&env, "tool_end").into_iter().map(|r| r.payload).collect();
    let add: Vec<&str> =
        ends.iter().filter(|e| e["name"] == "mcp__calc__add").filter_map(|e| e["output"].as_str()).collect();
    assert_eq!(add, ["5", "9"], "the old server kept working after the failed edit: {ends:?}");
    let read: Vec<&str> =
        ends.iter().filter(|e| e["name"] == "mcp__calc__probe_read").filter_map(|e| e["output"].as_str()).collect();
    assert_eq!(read, ["READ inside"], "the successful edit swapped in the new tools: {ends:?}");
    let notes: Vec<serde_json::Value> =
        rows(&env, "note").into_iter().map(|r| r.payload).filter(|p| p["class"] == "mcp").collect();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0]["detail"].as_str().unwrap().contains("keeping the previous version"), "{notes:?}");
    let ops: Vec<serde_json::Value> = rows(&env, "operation").into_iter().map(|r| r.payload).collect();
    assert_eq!(ops.len(), 2, "{ops:?}");
    for op in &ops {
        assert_eq!(
            (op["operation"].as_str(), op["scope"].as_str(), op["decision"].as_str()),
            (Some("mcp.reload"), Some("calc"), Some("once"))
        );
    }
}

#[test]
fn a_hot_removed_mcp_server_leaves_the_catalog_without_asking() {
    let env = Env::new(
        "mcp-hot-remove",
        json!({ "steps": [
            { "call": "mcp__calc__add", "args": { "a": 2, "b": 3 } },
            { "text": "before removal" },
            { "call": "mcp__calc__add", "args": { "a": 4, "b": 5 } },
            { "text": "after removal" }
        ] }),
    );
    env.config(&calc_config("\"mcp-fake\""));
    let mut d = tui(&env, 100);
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {}\ntype one\nkey enter\nwait \"before removal\" {}\n",
            budget(3000),
            budget(8000)
        ),
    );
    env.config("[learn]\nenabled = false\n");
    play(&mut d, &format!("type two\nkey enter\nwait \"after removal\" {}\n", budget(8000)));
    quit(&mut d);

    let reqs = env.requests();
    assert_eq!(reqs.len(), 4);
    assert!(tool_names(&reqs[1]).contains(&"mcp__calc__add".to_string()), "tool existed before removal");
    assert!(!tool_names(&reqs[2]).iter().any(|n| n.starts_with("mcp__")), "its tools left the catalog");
    assert!(last_tool_result(&reqs[3]).contains("unknown tool mcp__calc__add"), "{}", last_tool_result(&reqs[3]));
    assert!(rows(&env, "operation").is_empty(), "removal takes capability away and asks nobody");
}
