//! What the provider client used to swallow, as the journal now records it
//! (#48): retries, garbled chunks, a cut stream and a rejected parameter each
//! become one `note` row per model call, and a clean call leaves none.

use crate::common::*;
use serde_json::{Value, json};

fn notes(env: &Env) -> Vec<Value> {
    env.journal().into_iter().filter(|r| r.ty == "note").map(|r| r.payload).collect()
}

/// A note's `kind` and `count`, in journal order.
fn kinds(notes: &[Value]) -> Vec<(String, u64)> {
    notes.iter().map(|n| (n["kind"].as_str().unwrap().to_string(), n["count"].as_u64().unwrap())).collect()
}

#[test]
fn a_flaky_call_is_one_row_per_kind_and_the_turn_still_finishes() {
    let env = Env::new(
        "notes-flaky",
        json!({ "steps": [
            { "status": 503, "retry_after": 0 },
            { "status": 503, "retry_after": 0 },
            { "text": "all good now", "bad_chunks": 3 },
        ] }),
    );
    let out = env.run(&["run", "--json", "--no-learn", "hi"]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(env.requests().len(), 3, "two retries, then the answer");

    let notes = notes(&env);
    let mut found = kinds(&notes);
    found.sort();
    assert_eq!(found, [("bad_chunk".into(), 3), ("retry".into(), 2)], "{notes:?}");
    assert!(notes.iter().all(|n| n["class"] == "provider"));
    let retry = notes.iter().find(|n| n["kind"] == "retry").unwrap();
    assert!(retry["detail"].as_str().unwrap().contains("503"), "{notes:?}");

    // The notes land before the call's usage, and the answer arrived intact.
    let rows = env.journal();
    let seq = |ty: &str| rows.iter().find(|r| r.ty == ty).unwrap_or_else(|| panic!("no {ty} row")).seq;
    assert!(seq("request") < seq("note") && seq("note") < seq("usage"));
    let answer = rows.iter().rev().find(|r| r.ty == "assistant").unwrap();
    assert_eq!(answer.payload["message"]["content"], "all good now");

    // `--json` carries them too, and the transcript shows them.
    let printed = String::from_utf8_lossy(&out.stdout);
    assert!(printed.lines().filter(|l| l.contains(r#""event":"note""#)).count() == 2, "{printed}");
    let shown = text(&env.run(&["sessions", "show", &env.sessions()[0]]));
    assert!(shown.contains("note provider/retry x2") && shown.contains("note provider/bad_chunk x3"), "{shown}");
}

#[test]
fn a_clean_call_writes_no_note() {
    let env = Env::new("notes-clean", json!({ "steps": [{ "text": "fine" }] }));
    let out = env.run(&["run", "--no-learn", "hi"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(notes(&env).is_empty());
}

#[test]
fn a_stream_that_ends_without_a_finish_is_noted_then_continued() {
    let env = Env::new(
        "notes-cut",
        json!({ "steps": [
            { "text": "half an answ", "cut": true },
            { "text": "the whole answer" },
        ] }),
    );
    let out = env.run(&["run", "--json", "--no-learn", "hi"]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(env.requests().len(), 2, "the cut answer is not the turn's answer");
    let notes = notes(&env);
    assert_eq!(kinds(&notes), [("truncated".into(), 1)], "{notes:?}");
    assert!(notes[0]["detail"].as_str().unwrap().contains("[DONE]"));

    let rows = env.journal();
    let nudge = rows.iter().find(|r| r.ty == "nudge").expect("the model was asked to go on");
    assert_eq!(nudge.payload["why"], "truncated");
    let answer = rows.iter().rev().find(|r| r.ty == "assistant").unwrap();
    assert_eq!(answer.payload["message"]["content"], "the whole answer");
}

#[test]
fn a_rejected_parameter_is_noted_beside_the_error() {
    let rejected = r#"{"error":{"message":"Unsupported parameter: 'stream_options' is not allowed"}}"#;
    let env = Env::new("notes-param", json!({ "steps": [{ "status": 400, "body": rejected }] }));
    let out = env.run(&["run", "--no-learn", "hi"]);
    assert!(!out.status.success(), "a 400 is still fatal: {}", text(&out));
    assert_eq!(env.requests().len(), 1, "a 400 is not retried");

    let notes = notes(&env);
    assert_eq!(kinds(&notes), [("param_rejected".into(), 1)], "{notes:?}");
    assert!(notes[0]["detail"].as_str().unwrap().starts_with("stream_options:"), "{notes:?}");
    // The note is not a second error: the user-visible signal stays `error`.
    let errors = env.journal().into_iter().filter(|r| r.ty == "error").count();
    assert_eq!(errors, 1);
}

#[test]
fn insufficient_quota_is_fatal_without_retrying() {
    for field in ["code", "type"] {
        let body =
            json!({ "error": { field: "insufficient_quota", "message": "billing quota exhausted" } }).to_string();
        let env = Env::new(
            &format!("notes-quota-{field}"),
            json!({ "steps": [{ "status": 429, "retry_after": 0, "body": body }, { "text": "should not retry" }] }),
        );
        let out = env.run(&["run", "--no-learn", "hi"]);
        assert!(!out.status.success(), "{field}: {}", text(&out));
        assert!(text(&out).contains("billing quota exhausted"), "{field}: {}", text(&out));
        assert_eq!(env.requests().len(), 1, "{field}: a billing error is not transient");
        assert!(notes(&env).is_empty(), "{field}: no retry note");
        assert_eq!(env.journal().iter().filter(|r| r.ty == "error").count(), 1);
    }
}

#[test]
fn rate_limits_and_unrecognized_429_bodies_still_retry() {
    let bodies = [
        r#"{"error":{"code":"rate_limit_exceeded","message":"slow down"}}"#,
        r#"{"error":{"code":"rate_limit_exceeded","message":"insufficient_quota is not this error"}}"#,
        "not JSON",
        r#"{"error":{"code":null,"type":429}}"#,
    ];
    for (i, body) in bodies.iter().enumerate() {
        let env = Env::new(
            &format!("notes-rate-limit-{i}"),
            json!({ "steps": [{ "status": 429, "retry_after": 0, "body": body }, { "text": "recovered" }] }),
        );
        let out = env.run(&["run", "--no-learn", "hi"]);
        assert!(out.status.success(), "{body}: {}", text(&out));
        assert_eq!(env.requests().len(), 2, "{body}: one retry");
        assert_eq!(kinds(&notes(&env)), [("retry".into(), 1)], "{body}");
    }
}

#[test]
fn prefix_break_note_attributes_tools_changed_and_stays_quiet_when_stable() {
    // A multi-step turn that does not change tools or compact emits no prefix_break note.
    let stable = Env::new(
        "notes-prefix-stable",
        json!({ "steps": [
            { "call": "read", "args": { "path": "a.txt" } },
            { "text": "done" }
        ] }),
    );
    std::fs::write(stable.work.join("a.txt"), "hello\n").unwrap();
    let out = stable.run(&["run", "--no-learn", "read a"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        !notes(&stable).iter().any(|n| n["class"] == "cache"),
        "stable multi-step turn must not emit a prefix_break note: {:?}",
        notes(&stable)
    );

    // Calling enable_tools changes the tool definitions and records cache/prefix_break.
    let changed = Env::new(
        "notes-prefix-tools",
        json!({ "steps": [
            { "call": "enable_tools", "args": { "groups": ["skill-write"] } },
            { "text": "enabled" }
        ] }),
    );
    changed.config("[tools]\ninitial = [\"web\", \"memory\", \"history\", \"jobs\"]\n");
    let out = changed.run(&["run", "--no-learn", "turn on skill-write"]);
    assert!(out.status.success(), "{}", text(&out));
    let breaks: Vec<Value> = notes(&changed).into_iter().filter(|n| n["class"] == "cache").collect();
    assert_eq!(breaks.len(), 1, "{breaks:?}");
    assert_eq!(breaks[0]["kind"], "prefix_break");
    assert_eq!(breaks[0]["detail"], "tools_changed");
}
