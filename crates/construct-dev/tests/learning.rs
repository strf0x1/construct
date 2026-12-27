//! What the learning pass does with a model that answers badly: a reply it
//! can't read is asked for again, and a pass that failed leaves the session
//! unreviewed instead of recording that it taught nothing (ADR 0106).

use crate::common::*;
use serde_json::{Value, json};

const LESSON: &str = "Always answer in metric units";

fn good() -> String {
    json!({ "add": [{ "text": LESSON, "scope": "global" }] }).to_string()
}

/// A session with a follow-up in it, which the gate always reviews.
fn session(tag: &str, side: Value) -> (Env, String) {
    let env = Env::new(tag, json!({ "steps": [{ "text": "Six feet." }, { "text": "1.8 m." }], "side": side }));
    env.config("");
    assert!(env.run(&["run", "--no-learn", "how tall is the door?"]).status.success());
    assert!(env.run(&["run", "--no-learn", "-c", "in metric, as I keep saying"]).status.success());
    let id = env.sessions()[0].clone();
    (env, id)
}

fn learn(env: &Env, id: &str) -> String {
    let out = env.run(&["learn", "--session", id]);
    assert!(out.status.success(), "{}", text(&out));
    std::fs::read_to_string(env.home.join("learn.log")).unwrap()
}

fn reviewed(env: &Env, id: &str) -> bool {
    let state = std::fs::read_to_string(env.home.join("state.json")).unwrap_or_default();
    serde_json::from_str::<Value>(&state).unwrap_or_default()["reviewed_seq"][id].is_i64()
}

fn playbook(env: &Env) -> String {
    std::fs::read_to_string(env.home.join("memory/PLAYBOOK.json")).unwrap_or_default()
}

#[test]
fn a_reply_cut_off_by_its_cap_is_asked_for_again_with_more_room() {
    let cut = json!({ "text": "{\"add\": [{\"text\": \"Always ans", "length": true });
    let (env, id) = session("learn-cut", json!([cut, good()]));
    let log = learn(&env, &id);
    assert!(playbook(&env).contains(LESSON), "{log}");
    assert!(reviewed(&env, &id));
    let reqs = env.requests();
    let (first, again) = (&reqs[reqs.len() - 2], &reqs[reqs.len() - 1]);
    assert_eq!(first["messages"], again["messages"], "the same question");
    assert_eq!(again["max_tokens"].as_u64(), first["max_tokens"].as_u64().map(|n| n * 2));
}

#[test]
fn a_pass_that_cannot_be_read_leaves_the_session_to_be_reviewed_again() {
    let (env, id) = session("learn-unreadable", json!(["Sure, noted!", "All done.", good()]));
    let log = learn(&env, &id);
    assert!(log.contains("hybrid failed: the learning model's reply wasn't the JSON asked for"), "{log}");
    assert!(!log.contains("Nothing to save"), "{log}");
    assert!(!reviewed(&env, &id), "a failure isn't a review");
    let log = learn(&env, &id);
    assert!(playbook(&env).contains(LESSON), "{log}");
    assert!(reviewed(&env, &id));
}

#[test]
fn an_empty_answer_is_still_nothing_to_save() {
    let (env, id) = session("learn-empty", json!(["{}"]));
    let log = learn(&env, &id);
    assert!(log.contains("Nothing to save."), "{log}");
    assert!(reviewed(&env, &id));
    assert_eq!(env.requests().len(), 3, "two turns and one reflection, no second ask");
}
