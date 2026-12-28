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

fn seed_skill(home: &std::path::Path, name: &str, description: &str, body: &str, created: u64) {
    let dir = home.join("skills").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("SKILL.md"), format!("---\nname: {name}\ndescription: {description}\n---\n\n{body}\n"))
        .unwrap();
    let mut map: serde_json::Map<String, Value> = std::fs::read_to_string(home.join("skills").join(".usage.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    map.insert(name.to_string(), json!({ "created_at": created }));
    std::fs::write(home.join("skills").join(".usage.json"), serde_json::to_string(&map).unwrap()).unwrap();
}

fn head_ev(id: &str) -> construct_core::event::Event {
    construct_core::event::Event::Head {
        id: id.into(),
        harness: "construct".into(),
        version: "test".into(),
        cwd: "/tmp".into(),
        model: "m".into(),
        manifest: construct_core::manifest::Manifest::new(&construct_core::config::Config::default(), vec![]),
        parent_session: None,
        parent_call_id: None,
        origin: None,
        fork_of: None,
        fork_seq: None,
    }
}

fn fail_ev(id: &str, output: &str) -> construct_core::event::Event {
    construct_core::event::Event::ToolEnd {
        id: id.into(),
        name: "shell".into(),
        ok: false,
        output: output.into(),
        ms: 1,
        kind: construct_core::event::OutputKind::Plain,
        data: None,
        code: Some("x".into()),
        images: vec![],
    }
}

#[test]
fn skills_report_detects_recurrence_working_and_unproven_from_journal() {
    let env = Env::new("learn-report-seeded", json!({ "steps": [{ "text": "hi" }] }));
    env.config("");
    seed_skill(&env.home, "bad-fix", "Fix checksum mismatch errors", "Run the checksum fix.", 2);
    seed_skill(&env.home, "good-fix", "Fix missing flag errors", "Add the missing flag.", 2);
    seed_skill(&env.home, "brand-new", "Brand new skill", "Not yet used.", 99);
    std::fs::create_dir_all(env.home.join("learn")).unwrap();
    std::fs::write(
        env.home.join("learn").join("ledger.jsonl"),
        json!({ "ts": 1, "session": "s1", "cwd": "/tmp", "problem_class": "checksum mismatch", "summary": "checksum broke", "fix": "rerun checksum", "evidence": "ERR_CHECKSUM_MISMATCH" }).to_string() + "\n",
    )
    .unwrap();
    let path = env.journal_path(&env.work);
    {
        let db = construct_core::journal::Journal::open(&path).unwrap();
        drop(db);
    }
    let conn = rusqlite::Connection::open(&path).unwrap();
    let rows: Vec<(&str, i64, construct_core::event::Event)> = vec![
        ("s1", 1_000, head_ev("s1")),
        ("s1", 1_001, fail_ev("c1", "ERR_CHECKSUM_MISMATCH")),
        ("s2", 3_000, head_ev("s2")),
        ("s2", 3_001, fail_ev("c2", "ERR_CHECKSUM_MISMATCH")),
        ("s2", 3_002, construct_core::event::Event::Invoke { skill: "good-fix".into(), scope: "global".into() }),
        ("s3", 4_000, head_ev("s3")),
        ("s3", 4_001, construct_core::event::Event::Invoke { skill: "good-fix".into(), scope: "global".into() }),
    ];
    for (sid, at, ev) in rows {
        let v = serde_json::to_value(ev).unwrap();
        conn.execute(
            "INSERT INTO events (session_id, type, v, at_ms, payload) VALUES (?1, ?2, 1, ?3, ?4)",
            rusqlite::params![sid, v["event"].as_str().unwrap(), at, v.to_string()],
        )
        .unwrap();
    }
    let out = env.run(&["skills", "report"]);
    assert!(out.status.success(), "{}", text(&out));
    let s = text(&out);
    assert!(s.contains("bad-fix") && s.contains("failure keeps recurring"), "{s}");
    assert!(s.contains("good-fix") && s.contains("working"), "{s}");
    assert!(s.contains("brand-new") && s.contains("unproven"), "{s}");
}

#[test]
fn learn_records_usage_event_and_reports_cost() {
    let (env, id) = session("learn-usage-report", json!([good()]));
    let _ = learn(&env, &id);
    let rows = env.journal();
    assert!(
        rows.iter().any(|r| r.ty == "learn_usage"
            && r.payload["stage"] == "hybrid"
            && r.payload["calls"].as_u64().unwrap_or(0) >= 1),
        "{rows:?}"
    );
    let before = env.requests().len();
    let out = env.run(&["learn", "--report"]);
    assert!(out.status.success(), "{}", text(&out));
    let s = text(&out);
    assert!(s.contains("hybrid"), "{s}");
    assert!(s.contains("1 sessions reviewed"), "{s}");
    assert!(s.contains("prompt"), "{s}");
    assert_eq!(env.requests().len(), before, "report makes no model requests");
}

fn skill_json(name: &str, description: &str, body: &str) -> String {
    json!({ "skills": [{ "name": name, "description": description, "body": body }] }).to_string()
}

fn find_skill(env: &Env, name: &str) -> String {
    let mut found = None;
    for entry in std::fs::read_dir(env.home.join("projects")).unwrap().flatten() {
        let path = entry.path().join("skills").join(name).join("SKILL.md");
        if path.is_file() {
            found = Some(std::fs::read_to_string(path).unwrap());
        }
    }
    found.unwrap_or_else(|| panic!("no kit skill {name} under {:?}", env.home.join("projects")))
}

#[test]
fn hybrid_skill_patch_logs_diff_size_and_caps_overfit_growth() {
    let bloat: Vec<String> =
        (1..=35).map(|i| format!("{i}. Task-specific note {i} for this one session only.")).collect();
    let env = Env::new(
        "learn-hybrid-cap",
        json!({
            "steps": [
                { "text": "released the crate" }, { "text": "released again" },
                { "text": "released with a pitfall" }, { "text": "released again" },
                { "text": "released with task notes" }, { "text": "released again" },
            ],
            "side": [
                skill_json("release-flow", "Use when cutting a release. Not for ordinary changes.", "1. Bump the version.\n2. Run ./tools/checksum after the bump.\n3. Tag it."),
                skill_json("release-flow", "Use when cutting a release. Not for ordinary changes.", "1. Bump the version.\n2. Run ./tools/checksum after the bump.\n3. Tag it.\nPitfall: checksum needs the bumped version file present."),
                skill_json("release-flow", "Use when cutting a release. Not for ordinary changes.", &bloat.join("\n")),
            ],
        }),
    );
    std::fs::write(env.work.join(".git"), "gitdir: /tmp/none").unwrap();
    env.config("");
    let run = |args: &[&str]| {
        let out = env.run(args);
        assert!(out.status.success(), "{}", text(&out));
    };
    run(&["run", "--no-learn", "release the crate. I always do this on Fridays."]);
    run(&["run", "--no-learn", "-c", "release it again, always the same way"]);
    let id = env.sessions()[0].clone();
    let log = learn(&env, &id);
    assert!(find_skill(&env, "release-flow").contains("Tag it"), "{log}");
    assert!(log.contains("lines,") && log.contains("bytes"), "{log}");
    run(&["run", "--no-learn", "-c", "release again; always run checksum after the bump"]);
    let log = learn(&env, &id);
    let body = find_skill(&env, "release-flow");
    assert!(body.contains("Pitfall: checksum needs the bumped version file present"), "{body}\n{log}");
    assert!(
        log.contains("rewrote release-flow/SKILL.md (+") && log.contains("lines,") && log.contains("bytes)"),
        "{log}"
    );
    run(&["run", "--no-learn", "-c", "release again with all the task notes; I always do this on Fridays"]);
    let log = learn(&env, &id);
    assert!(log.contains("refused patch to release-flow") && log.contains("exceeds per-patch growth cap"), "{log}");
    let body = find_skill(&env, "release-flow");
    assert!(!body.contains("Task-specific note"), "{body}");
    assert!(body.contains("Pitfall: checksum needs the bumped version file present"), "{body}");
}

#[test]
fn skills_strategy_review_enforces_patch_cap_and_logs_diff() {
    let old = "1. Check deploy.";
    let bloat = format!(
        "{old}\n{}",
        (1..=30).map(|i| format!("{i}. Bloat note {i} for this one session.")).collect::<Vec<_>>().join("\n")
    );
    let env = Env::new(
        "learn-skills-cap",
        json!({
            "steps": [
                { "call": "skill", "args": { "name": "deploy-check" } },
                { "text": "deploy checked" },
                { "call": "skill_manage", "args": { "action": "patch", "name": "deploy-check", "old_string": old, "new_string": bloat } },
                { "call": "skill_manage", "args": { "action": "patch", "name": "deploy-check", "old_string": old, "new_string": "1. Check deploy.\n2. Verify the health check.\n3. Confirm the logs." } },
                { "text": "Nothing to save." },
            ],
            "side": [json!({ "observations": [] })],
        }),
    );
    env.config("[learn]\nstrategy = \"skills\"\n");
    let dir = env.home.join("skills/deploy-check");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        "---\nname: deploy-check\ndescription: Use when checking a deploy. Not for other work.\n---\n\n1. Check deploy.\n",
    )
    .unwrap();
    let out = env.run(&["run", "--no-learn", "check the deploy, always the same way"]);
    assert!(out.status.success(), "{}", text(&out));
    let id = env.sessions()[0].clone();
    let log = learn(&env, &id);
    let body = std::fs::read_to_string(dir.join("SKILL.md")).unwrap();
    assert!(body.contains("Verify the health check") && body.contains("Confirm the logs"), "{body}\n{log}");
    assert!(!body.contains("Bloat note"), "{body}");
    assert!(log.contains("refused patch to deploy-check") && log.contains("per-patch growth cap"), "{log}");
    assert!(log.contains("+2/-0 lines,"), "{log}");
}

#[test]
fn an_empty_answer_is_still_nothing_to_save() {
    let (env, id) = session("learn-empty", json!(["{}"]));
    let log = learn(&env, &id);
    assert!(log.contains("Nothing to save."), "{log}");
    assert!(reviewed(&env, &id));
    assert_eq!(env.requests().len(), 3, "two turns and one reflection, no second ask");
}
