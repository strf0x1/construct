//! Wake scripts end to end (#417, ADR 0079): a real `construct watch` with a
//! JS filter in `$CONSTRUCT_HOME/scripts/wakes/`. Noisy events are dropped
//! before any model call until the script's persisted count trips; an edit
//! on disk takes effect on the next event without a restart; a broken edit
//! keeps the previous version running and leaves a `note` row in the session
//! the next wake reaches. A project's proposed filter (#436) is approved into
//! its kit and runs unattended in the project's watch. Assertions read the
//! requests the model got and the journal, never only what was printed.

use crate::common::*;
use crate::wakes::{emit, file, rows, stop, wait_rows, watch};
use construct_dev::drive;
use serde_json::{Value, json};

const CONFIG: &str = "[learn]\nenabled = false\n\
                      [tools]\ninitial = [\"scripts\"]\n\
                      [[wakes]]\nname = \"disk\"\nkind = \"cli\"\nsession = \"dedicated\"\n";

const COUNT: &str = r#"
export const wake = { on: ["disk"] };
export async function onEvent(event, ctx) {
  const n = (ctx.state.get("n") ?? 0) + 1;
  ctx.state.set("n", n);
  ctx.log(`seen ${n}`);
  if (n >= 3) {
    ctx.state.delete("n");
    ctx.wake({ summary: `disk noisy ${n} times, last: ${event.summary}` });
  }
}
"#;

const EVERY: &str = r#"
export const wake = { on: ["disk"] };
export function onEvent(event, ctx) { ctx.wake({ summary: `v2 ${event.summary}` }); }
"#;

fn script(env: &Env, src: &str) {
    let dir = env.home.join("scripts").join("wakes");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("gate.js"), src).unwrap();
}

#[test]
fn a_script_filters_wakes_at_zero_tokens_and_reloads_without_a_restart() {
    let env = Env::new("wk-script", json!({ "steps": [{ "text": "one" }, { "text": "two" }, { "text": "three" }] }));
    env.config(CONFIG);
    script(&env, COUNT);
    let w = watch(&env);

    // Two noisy events: dropped by the script, no session, no request.
    emit(&env, &["disk", "--summary", "a"]);
    emit(&env, &["disk", "--summary", "b"]);
    // The third trips the count; the model sees the script's summary.
    emit(&env, &["disk", "--summary", "c"]);
    wait_rows(&env, "turn_end", 1);
    assert_eq!(env.requests().len(), 1, "the dropped events cost nothing:\n{}", file(&env, "watch.err"));
    let received = rows(&env, "wake_received");
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].payload["summary"], "disk noisy 3 times, last: c");

    // Edit on disk: the next event runs the new version, same process.
    script(&env, EVERY);
    emit(&env, &["disk", "--summary", "d"]);
    wait_rows(&env, "turn_end", 2);

    // A broken edit: v2 keeps running, and the wake it passes carries a note.
    script(&env, "export const wake = { on: [\"disk\"] }; export function onEvent( {");
    emit(&env, &["disk", "--summary", "e"]);
    wait_rows(&env, "turn_end", 3);
    stop(&env, w);

    let summaries: Vec<String> =
        rows(&env, "wake_received").iter().map(|r| r.payload["summary"].as_str().unwrap_or("").to_string()).collect();
    assert_eq!(summaries, ["disk noisy 3 times, last: c", "v2 d", "v2 e"]);
    assert_eq!(env.requests().len(), 3);

    let notes = rows(&env, "note");
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(
        (notes[0].payload["class"].as_str(), notes[0].payload["kind"].as_str()),
        (Some("script"), Some("reload_failed"))
    );
    let detail = notes[0].payload["detail"].as_str().unwrap_or("");
    assert!(detail.contains("wakes/gate.js") && detail.contains("keeping the previous version"), "{detail}");
    // The note is in the session the wake reached, before that wake.
    let last = &rows(&env, "wake_received")[2];
    assert_eq!(notes[0].session, last.session);
    assert!(notes[0].seq < last.seq);

    let err = file(&env, "watch.err");
    assert!(err.contains("construct: script loaded wakes/gate.js"), "{err}");
    assert!(err.contains("construct: script wakes/gate.js: seen 2"), "ctx.log reaches stderr: {err}");
}

const PROBE: &str = r#"
export const wake = { on: ["svc"] };
export async function onEvent(event, ctx) {
  const status = await ctx.tools.read({ path: "status.txt" });
  const down = status.includes("DOWN");
  ctx.log(`probe ${event.summary}: ${down ? "down" : "up"}`);
  if (down) ctx.wake({ summary: "service down" });
}
"#;

/// Wait until `watch.err` says `needle`: the filter has finished an event.
fn wait_err(env: &Env, needle: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(budget(10_000));
    while !file(env, "watch.err").contains(needle) {
        assert!(std::time::Instant::now() < deadline, "no {needle:?} in:\n{}", file(env, "watch.err"));
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
}

#[test]
fn a_script_looks_with_a_read_only_tool_before_it_wakes() {
    let env = Env::new("wk-probe", json!({ "steps": [{ "text": "on it" }] }));
    env.config(&CONFIG.replace("\"disk\"", "\"svc\""));
    script(&env, PROBE);
    std::fs::write(env.work.join("status.txt"), "all up\n").unwrap();
    let w = watch(&env);

    // The probe says no: dropped before any session, at zero tokens.
    emit(&env, &["svc", "--summary", "a"]);
    wait_err(&env, "probe a: up");
    emit(&env, &["svc", "--summary", "b"]);
    wait_err(&env, "probe b: up");
    assert!(env.requests().is_empty(), "{}", file(&env, "watch.err"));
    assert!(rows(&env, "wake_received").is_empty());

    // The probe says yes: one wake, carrying what the filter looked at.
    std::fs::write(env.work.join("status.txt"), "db DOWN\n").unwrap();
    emit(&env, &["svc", "--summary", "c"]);
    wait_rows(&env, "turn_end", 1);
    stop(&env, w);
    assert_eq!(env.requests().len(), 1);

    let received = rows(&env, "wake_received");
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].payload["summary"], "service down");
    let looked = rows(&env, "child_tool");
    assert_eq!(looked.len(), 1, "{looked:?}");
    let row = &looked[0];
    assert_eq!((row.payload["name"].as_str(), row.payload["ok"].as_bool()), (Some("read"), Some(true)));
    assert_eq!(row.payload["parent"], received[0].payload["id"], "under the wake it decided");
    assert!(row.payload["output"].as_str().is_some_and(|o| o.contains("DOWN")), "{:?}", row.payload);
    // In the session the wake reached, before the wake.
    assert_eq!(row.session, received[0].session);
    assert!(row.seq < received[0].seq);
    // The model is told about the wake, never about the filter's look.
    let sent = env.requests()[0].to_string();
    assert!(sent.contains("service down") && !sent.contains("status.txt"), "{sent}");
}

/// A project wake filter the agent proposes, in `.construct/scripts/wakes/`.
fn proposed_wake(env: &Env, name: &str, src: &str) {
    let dir = env.work.join(".construct").join("scripts").join("wakes");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{name}.js")), src).unwrap();
}

/// Where an approved copy of the project's `name` lands: its kit, in the home.
fn approved_wake(env: &Env, name: &str) -> Vec<std::path::PathBuf> {
    let Ok(kits) = std::fs::read_dir(env.home.join("projects")) else { return vec![] };
    kits.flatten()
        .map(|k| k.path().join("scripts").join("wakes").join(format!("{name}.js")))
        .filter(|p| p.exists())
        .collect()
}

#[test]
fn a_proposed_wake_filter_nobody_approves_never_runs_and_a_broken_one_is_not_asked_about() {
    let env = Env::new(
        "wk-propose-headless",
        json!({ "steps": [
            { "call": "script", "args": { "action": "propose", "name": "gate", "kind": "wake" } },
            { "call": "script", "args": { "action": "propose", "name": "broken", "kind": "wake" } },
            { "call": "script", "args": { "action": "list" } },
            { "text": "could not" }
        ] }),
    );
    env.config(CONFIG);
    proposed_wake(&env, "gate", EVERY);
    proposed_wake(&env, "broken", "export const wake = { on: [\"disk\"] }; export function onEvent( {");
    let out = env.run(&["run", "--json", "--no-learn", "propose a wake filter"]);
    assert!(out.status.success(), "{}", text(&out));
    let reqs = env.requests();
    let refused = last_tool_result(&reqs[1]);
    assert!(refused.contains("was not approved, so it will not run"), "{refused}");
    let broken = last_tool_result(&reqs[2]);
    assert!(broken.contains("does not load, so nothing was asked"), "{broken}");
    let list = last_tool_result(&reqs[3]);
    assert!(list.contains("wake gate (.construct/scripts/wakes): not approved"), "{list}");
    assert!(approved_wake(&env, "gate").is_empty() && approved_wake(&env, "broken").is_empty());
    // Only the loadable script was put to the user.
    let ops: Vec<Value> = rows(&env, "operation").into_iter().map(|r| r.payload).collect();
    assert_eq!(ops.len(), 1, "{ops:?}");
    assert_eq!(
        (ops[0]["operation"].as_str(), ops[0]["scope"].as_str(), ops[0]["decision"].as_str()),
        (Some("script.approve"), Some("wake:gate"), Some("deny"))
    );
    assert!(ops[0]["detail"].as_str().unwrap().contains("export const wake"), "the user is shown the source");
}

#[test]
fn an_approved_wake_filter_runs_unattended_in_the_projects_watch() {
    let env = Env::new(
        "wk-pr",
        json!({ "steps": [
            { "call": "script", "args": { "action": "propose", "name": "gate", "kind": "wake" } },
            { "text": "proposed" },
            { "text": "handled one" },
            { "text": "handled two" }
        ] }),
    );
    env.config(CONFIG);
    proposed_wake(&env, "gate", EVERY);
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
            "wait \"ask construct\" {}\ntype propose a wake filter\nkey enter\nwait \"PERMISSION\" {}\nwait \"script.approve (wake:gate)\" {}\nsleep 600\ntype y\nwait \"proposed\" {}\n",
            budget(3000),
            budget(8000),
            budget(8000),
            budget(8000)
        ),
    );
    d.send(b"/quit\r").unwrap();
    // The session's turn is over: its turn_end is already in the journal, so
    // the waits below count it.
    wait_rows(&env, "turn_end", 1);

    // The approved copy is in the project's kit, exactly what was proposed.
    let copies = approved_wake(&env, "gate");
    assert_eq!(copies.len(), 1, "one approved copy, in the project's kit");
    assert_eq!(std::fs::read_to_string(&copies[0]).unwrap(), EVERY);

    // The project's watch runs it unattended: the event passes, shaped by
    // the approved script, in one request.
    let w = watch(&env);
    emit(&env, &["disk", "--summary", "a"]);
    wait_rows(&env, "turn_end", 2);
    // A later edit to the project's file changes nothing: the approved copy
    // is what runs.
    proposed_wake(&env, "gate", &EVERY.replace("v2", "v3"));
    emit(&env, &["disk", "--summary", "b"]);
    wait_rows(&env, "turn_end", 3);
    stop(&env, w);

    let summaries: Vec<String> =
        rows(&env, "wake_received").iter().map(|r| r.payload["summary"].as_str().unwrap_or("").to_string()).collect();
    assert_eq!(summaries, ["v2 a", "v2 b"], "the approved copy runs, not the edited file");
    // One request per wake, on top of the session's own two.
    let wakes = env.requests().into_iter().filter(|r| r.to_string().contains("Wake event received")).count();
    assert_eq!(wakes, 2, "one request per wake");
    let ops: Vec<Value> = rows(&env, "operation").into_iter().map(|r| r.payload).collect();
    assert_eq!((ops.len(), ops[0]["decision"].as_str()), (1, Some("once")), "{ops:?}");
    assert_eq!(ops[0]["scope"].as_str(), Some("wake:gate"));
}
