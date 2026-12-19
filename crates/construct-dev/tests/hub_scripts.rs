//! Wake scripts pushed from the hub (#421): a real `construct hub` pushes,
//! lists and removes a real running `construct peer`'s wake scripts over the
//! peer link's `script` channel. A pushed script acts on the very next
//! `[[wakes]]` event with no restart; a push that fails to compile keeps the
//! previous version live and the CLI shows the peer's validation error; a
//! peer that is not connected is refused, not queued. Assertions read the
//! wake events the peer journaled, the requests its model got and the files
//! in its home, never only what was printed.
//!
//! Hub and peer share one home, as in `peer_wakes.rs`, so `wake emit`
//! reaches the peer's socket and `Env::journal` reads the peer's journal.

use crate::common::*;
use crate::hub::command;
use crate::peer_acp::{free_port, hub_on, join, ok, stop};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const CONFIG: &str = "[learn]\nenabled = false\n\
    [[wakes]]\nname = \"disk\"\nkind = \"cli\"\nsession = \"dedicated\"\n";

const GATE: &str = r#"
export const wake = { on: ["disk"] };
export function onEvent(event, ctx) {
  if (event.summary === "noise") return;
  ctx.wake({ summary: `gated ${event.summary}` });
}
"#;

fn emit(env: &Env, summary: &str) {
    let out = env.run(&["wake", "emit", "disk", "--summary", summary]);
    assert!(out.status.success(), "wake emit: {}", text(&out));
}

/// The summaries of the wakes the peer received, in order.
fn received(env: &Env) -> Vec<String> {
    env.journal()
        .into_iter()
        .filter(|r| r.ty == "wake_received")
        .map(|r| r.payload["summary"].as_str().unwrap_or("").to_string())
        .collect()
}

/// Wait until the peer has finished `n` wake turns.
fn turns(env: &Env, n: usize) {
    let deadline = Instant::now() + Duration::from_millis(budget(15_000));
    while env.journal().iter().filter(|r| r.ty == "turn_end").count() < n {
        if Instant::now() > deadline {
            let peer = std::fs::read_to_string(env.dir.join("peer.stderr")).unwrap_or_default();
            panic!("the peer never finished {n} wake turns; got {:?}\npeer:\n{peer}", received(env));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn list(env: &Env) -> Value {
    serde_json::from_str(&ok(env, &["hub", "script", "list", "old-pc", "--json"])).unwrap()
}

fn push(env: &Env, file: &std::path::Path) -> std::process::Output {
    command(env, &["hub", "script", "push", "old-pc", file.to_str().unwrap()]).output().unwrap()
}

#[test]
fn a_pushed_wake_script_filters_the_next_event_and_a_broken_push_keeps_it_live() {
    let env = Env::new(
        "hub-script",
        json!({ "steps": [{ "text": "one" }, { "text": "two" }, { "text": "three" }, { "text": "four" }] }),
    );
    env.config(CONFIG);
    let hub = hub_on(&env, free_port());
    let peer = join(&env);
    assert_eq!(list(&env), json!([]), "no scripts yet");

    // Before any push, an event passes as it is.
    emit(&env, "a");
    turns(&env, 1);

    // The push is live before it is answered: the next event runs it.
    let gate = env.dir.join("gate.js");
    std::fs::write(&gate, GATE).unwrap();
    let out = push(&env, &gate);
    assert!(out.status.success(), "push: {}", text(&out));
    assert!(text(&out).contains("hub: pushed wakes/gate.js to old-pc; live"), "{}", text(&out));
    let on_disk = env.home.join("scripts/wakes/gate.js");
    assert_eq!(std::fs::read_to_string(&on_disk).unwrap(), GATE);
    assert_eq!(list(&env), json!([{ "name": "gate", "live": true }]));
    emit(&env, "noise");
    emit(&env, "b");
    turns(&env, 2);

    // A push that does not compile: the CLI shows why, and gate.js stays.
    let broken = env.dir.join("broken/gate.js");
    std::fs::create_dir_all(broken.parent().unwrap()).unwrap();
    std::fs::write(&broken, "export const wake = { on: [\"disk\"] }; export function onEvent( {").unwrap();
    let out = push(&env, &broken);
    let said = text(&out);
    assert!(!out.status.success(), "a broken push must fail: {said}");
    assert!(said.contains("wakes/gate.js") && said.contains("the previous version stays live"), "{said}");
    assert!(said.to_lowercase().contains("error"), "the validation error reaches the CLI: {said}");
    assert_eq!(std::fs::read_to_string(&on_disk).unwrap(), GATE, "the live version's file is untouched");
    assert_eq!(list(&env), json!([{ "name": "gate", "live": true }]));
    emit(&env, "c");
    turns(&env, 3);

    // Names that are not plain stems never leave the CLI.
    let odd = env.dir.join("not a name.js");
    std::fs::write(&odd, GATE).unwrap();
    let out = push(&env, &odd);
    assert!(!out.status.success() && text(&out).contains("is not a script name"), "{}", text(&out));
    let args = ["hub", "script", "push", "old-pc", gate.to_str().unwrap(), "--kind", "other"];
    let out = command(&env, &args).output().unwrap();
    assert!(!out.status.success() && text(&out).contains("`wake` or `tool`"), "{}", text(&out));

    // Removal stops the filter at once.
    assert!(ok(&env, &["hub", "script", "remove", "old-pc", "gate"]).contains("removed wakes/gate.js from old-pc"));
    assert!(!on_disk.exists());
    assert_eq!(list(&env), json!([]));
    let again = command(&env, &["hub", "script", "remove", "old-pc", "gate"]).output().unwrap();
    assert!(!again.status.success() && text(&again).contains("no wake script gate"), "{}", text(&again));
    emit(&env, "d");
    turns(&env, 4);

    assert_eq!(received(&env), ["a", "gated b", "gated c", "d"], "noise was dropped by the pushed script");
    assert_eq!(env.requests().len(), 4, "the dropped event cost no model call");
    let peer_log = std::fs::read_to_string(env.dir.join("peer.stderr")).unwrap_or_default();
    assert!(peer_log.contains("peer: the hub pushed wake script gate"), "{peer_log}");

    // A peer that is not connected is refused, never queued.
    let mut peer = peer;
    let _ = peer.kill();
    let _ = peer.wait();
    let deadline = Instant::now() + Duration::from_millis(budget(10_000));
    let refused = loop {
        let out = command(&env, &["hub", "script", "list", "old-pc"]).output().unwrap();
        if !out.status.success() {
            break text(&out);
        }
        assert!(Instant::now() < deadline, "the hub never saw the peer go");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(refused.contains("old-pc is not connected"), "{refused}");
    let out = push(&env, &gate);
    assert!(!out.status.success() && text(&out).contains("not connected"), "{}", text(&out));
    assert!(!on_disk.exists(), "nothing was written for a peer that is away");
    stop(&env, peer, hub);
}

const TOOL_CONFIG: &str = "[learn]\nenabled = false\n[tools]\ninitial = [\"scripts\"]\n";

const HELLO: &str = r#"
export const meta = {
  description: "Greet someone",
  schema: { type: "object", properties: { who: { type: "string" } }, required: ["who"] },
};
export function run(args) { return `hello ${args.who}`; }
"#;

#[test]
fn a_pushed_tool_script_is_a_tool_on_the_peers_next_turn() {
    let env = Env::new(
        "hub-tool",
        json!({ "steps": [
            { "call": "hello", "args": { "who": "world" } },
            { "text": "greeted" }
        ] }),
    );
    env.config(TOOL_CONFIG);
    let hub = hub_on(&env, free_port());
    let peer = join(&env);

    let file = env.dir.join("hello.js");
    std::fs::write(&file, HELLO).unwrap();
    let args = ["hub", "script", "push", "old-pc", file.to_str().unwrap(), "--kind", "tool"];
    let out = command(&env, &args).output().unwrap();
    assert!(out.status.success(), "push: {}", text(&out));
    assert!(text(&out).contains("hub: pushed tools/hello.js to old-pc; live"), "{}", text(&out));
    let on_disk = env.home.join("scripts/tools/hello.js");
    assert_eq!(std::fs::read_to_string(&on_disk).unwrap(), HELLO);
    let tool_list: Value =
        serde_json::from_str(&ok(&env, &["hub", "script", "list", "old-pc", "--json", "--kind", "tool"])).unwrap();
    assert_eq!(tool_list, json!([{ "name": "hello", "live": true }]));
    assert_eq!(list(&env), json!([]), "tool scripts are not in the default wake list");

    let waited = ok(&env, &["hub", "prompt", "old-pc", "greet", "someone", "--wait"]);
    assert!(waited.contains("greeted"), "{waited}");
    let reqs = env.requests();
    assert_eq!(reqs.len(), 2, "one model step for the tool call, one after its result");
    let defs = reqs[0]["tools"].as_array().unwrap();
    assert!(defs.iter().any(|t| t["function"]["name"] == "hello"), "the pushed tool is offered: {defs:?}");
    assert!(last_tool_result(&reqs[1]).contains("hello world"), "{}", last_tool_result(&reqs[1]));

    // A broken tool push fails and leaves the live version on disk.
    let broken = env.dir.join("broken/hello.js");
    std::fs::create_dir_all(broken.parent().unwrap()).unwrap();
    std::fs::write(&broken, "export function run( {").unwrap();
    let args = ["hub", "script", "push", "old-pc", broken.to_str().unwrap(), "--kind", "tool"];
    let out = command(&env, &args).output().unwrap();
    let said = text(&out);
    assert!(
        !out.status.success() && said.contains("tools/hello.js") && said.contains("the previous version stays live"),
        "{said}"
    );
    assert_eq!(std::fs::read_to_string(&on_disk).unwrap(), HELLO);

    assert!(
        ok(&env, &["hub", "script", "remove", "old-pc", "hello", "--kind", "tool"])
            .contains("removed tools/hello.js from old-pc")
    );
    assert!(!on_disk.exists());
    assert_eq!(ok(&env, &["hub", "script", "list", "old-pc", "--json", "--kind", "tool"]).trim(), "[]");
    let again = command(&env, &["hub", "script", "remove", "old-pc", "hello", "--kind", "tool"]).output().unwrap();
    assert!(!again.status.success() && text(&again).contains("no tool script hello"), "{}", text(&again));
    stop(&env, peer, hub);
}
