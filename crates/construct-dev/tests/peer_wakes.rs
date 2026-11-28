//! Wake lanes at the hub (#418, ADR 0079): a real `construct peer` with
//! `[[wakes]]` wakes itself (`construct wake emit` on its `wake.sock`), and a
//! real `construct hub` learns the session from the peer's turn reports,
//! loads its transcript, holds its permission question as a lane apart from
//! the interactive session, and hears a lane that ran while the hub was gone
//! once the peer attaches again. Assertions read what the hub reports
//! (`hub sessions|session|status --json`) and the peer's journal.
//!
//! Hub and peer share one home, as in `peer_acp.rs`, so `wake emit` reaches
//! the peer's socket and `Env::journal` reads the peer's journal.

use crate::common::*;
use crate::hub::{command, status};
use crate::peer_acp::{free_port, hub_on, join, ok, rows, stop, wait_log};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const BASE: &str = "[router]\nmode = \"local\"\n[learn]\nenabled = false\n\
    [[wakes]]\nname = \"alert\"\nkind = \"cli\"\nsession = \"dedicated\"\nprompt = \"Look into the alert.\"\n";

fn sessions(env: &Env) -> Value {
    serde_json::from_str(&ok(env, &["hub", "sessions", "old-pc", "--json"])).unwrap()
}

/// Poll `f` until `done` holds on what it returns.
fn wait(env: &Env, what: &str, f: impl Fn() -> Value, done: impl Fn(&Value) -> bool) -> Value {
    let deadline = Instant::now() + Duration::from_millis(budget(20_000));
    loop {
        let v = f();
        if done(&v) {
            return v;
        }
        if Instant::now() > deadline {
            let hub = std::fs::read_to_string(env.dir.join("hub.stderr")).unwrap_or_default();
            let peer = std::fs::read_to_string(env.dir.join("peer.stderr")).unwrap_or_default();
            panic!("timed out waiting for {what}; last {v:#}\nhub:\n{hub}\npeer:\n{peer}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn lane(env: &Env, sid: &str) -> Value {
    let out = command(env, &["hub", "session", "old-pc", "--session", sid, "--json"]).output().unwrap();
    serde_json::from_slice(&out.stdout).unwrap_or(Value::Null)
}

fn emit(env: &Env, summary: &str) {
    let out = env.run(&["wake", "emit", "alert", "--summary", summary]);
    assert!(out.status.success(), "wake emit: {}", text(&out));
}

#[test]
fn a_wake_asks_on_its_own_lane_while_the_interactive_session_answers_a_prompt() {
    let outside = Env::dir_for("pw-ask").join("outside/log.txt");
    let env = Env::new(
        "pw-ask",
        json!({ "steps": [
            { "call": "read", "args": { "path": outside.display().to_string() } },
            { "text": "interactive answer" },
            { "text": "wake done" }
        ] }),
    );
    env.config(BASE);
    std::fs::create_dir_all(outside.parent().unwrap()).unwrap();
    std::fs::write(&outside, "disk at 99%\n").unwrap();
    let hub = hub_on(&env, free_port());
    let peer = join(&env);

    // The peer wakes itself; the hub hears of the session and holds its
    // question on a lane.
    emit(&env, "disk filling");
    let listed = wait(&env, "a lane asking", || sessions(&env), |v| v["lanes"][0]["attention"] == "permission");
    assert!(listed["session"].is_null(), "no interactive session yet: {listed:#}");
    let sid = listed["lanes"][0]["session"].as_str().unwrap().to_string();
    let st = status(&env);
    let q = &st["peers"][0]["questions"][0];
    assert_eq!(q["session"], sid.as_str(), "status names the asking lane: {st:#}");
    assert!(q["title"].as_str().unwrap().contains("log.txt"), "{q}");
    let printed = ok(&env, &["hub", "status"]);
    assert!(
        printed.contains("1 wake lanes, 1 need attention") && printed.contains("! waiting for permission"),
        "{printed}"
    );

    // The interactive session runs a prompt to the end meanwhile.
    let waited = ok(&env, &["hub", "prompt", "old-pc", "say", "hi", "--wait"]);
    assert!(waited.contains("interactive answer"), "{waited}");
    let main = sessions(&env);
    let main_sid = main["session"].as_str().unwrap().to_string();
    assert_ne!(main_sid, sid, "the prompt got its own session");
    assert_eq!(main["lanes"][0]["state"], "waiting", "the wake still waits: {main:#}");
    let view: Value = serde_json::from_str(&ok(&env, &["hub", "session", "old-pc", "--json"])).unwrap();
    assert!(view["questions"].as_array().is_none_or(Vec::is_empty), "the interactive view has no question: {view:#}");

    // Answering on the lane lets the wake's read run.
    let wrong = command(&env, &["hub", "answer", "old-pc", "once", "--session", "nope"]).output().unwrap();
    assert!(!wrong.status.success() && text(&wrong).contains("no session nope"), "{}", text(&wrong));
    ok(&env, &["hub", "answer", "old-pc", "once", "--session", &sid]);
    let done = wait(&env, "the wake to finish", || lane(&env, &sid), |v| v["turn"]["state"] == "idle");
    assert_eq!((done["wake"].as_bool(), done["attached"].as_bool()), (Some(true), Some(true)), "{done:#}");
    let transcript = done["transcript"].as_str().unwrap();
    assert!(transcript.contains("[completed]") && transcript.contains("wake done"), "{transcript}");
    assert!(sessions(&env)["lanes"][0]["attention"].is_null());

    // On the peer: the wake ran in a session the wake started, the read ran
    // once, and the prompt ran in another.
    let ends = rows(&env, "tool_end");
    assert_eq!(ends.len(), 1, "{ends:?}");
    assert!(ends[0]["output"].as_str().unwrap().contains("disk at 99%"));
    let heads: Vec<Row> = env.journal().into_iter().filter(|r| r.ty == "head").collect();
    let wake_head = heads.iter().find(|h| h.session == sid).expect("the lane's session is the wake's");
    assert_eq!(wake_head.payload["origin"]["kind"], "wake");
    assert!(heads.iter().any(|h| h.session == main_sid && h.payload["origin"].is_null()));
    stop(&env, peer, hub);
}

#[test]
fn a_wake_that_ran_while_the_hub_was_gone_shows_up_when_the_peer_attaches_again() {
    let env = Env::new("pw-away", json!({ "steps": [{ "text": "quiet check passed" }] }));
    env.config(BASE);
    let port = free_port();
    let hub = hub_on(&env, port);
    let peer = join(&env);

    ok(&env, &["hub", "stop"]);
    let mut hub = hub;
    let _ = hub.wait();
    emit(&env, "nightly check");
    let deadline = Instant::now() + Duration::from_millis(budget(15_000));
    while rows(&env, "turn_end").is_empty() {
        assert!(Instant::now() < deadline, "the detached peer never ran its wake");
        std::thread::sleep(Duration::from_millis(50));
    }

    let hub = hub_on(&env, port);
    wait_log(&env, "joined the hub as old-pc", 2);
    let listed = wait(&env, "the lane", || sessions(&env), |v| v["lanes"][0]["state"] == "idle");
    let sid = listed["lanes"][0]["session"].as_str().unwrap().to_string();
    let seen = wait(
        &env,
        "its transcript",
        || lane(&env, &sid),
        |v| v["transcript"].as_str().is_some_and(|t| t.contains("quiet check passed")),
    );
    assert_eq!(seen["turn"]["stopReason"], "end_turn", "{seen:#}");
    assert!(seen["questions"].as_array().is_none_or(Vec::is_empty));
    assert!(listed["lanes"][0]["attention"].is_null(), "a routine wake stays quiet: {listed:#}");
    assert!(!ok(&env, &["hub", "status"]).contains("need attention"));
    assert_eq!(env.requests().len(), 1, "loading the lane ran nothing");
    stop(&env, peer, hub);
}
