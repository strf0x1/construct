//! The agent's `wake` tool end to end (#421): the real binary, a scripted
//! model, a fresh home. An ephemeral wake fires as a turn of its own and is
//! gone with the process; a persistent one reaches `config.toml` only once a
//! person approves it.

use crate::common::*;
use crate::wakes::{emit, stop, wait_rows, watch};
use construct_dev::drive;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const QUIET: &str = "[learn]\nenabled = false\n[tools]\ninitial = [\"wakes\"]\n";

fn rows(env: &Env, ty: &str) -> Vec<Row> {
    env.journal().into_iter().filter(|r| r.ty == ty).collect()
}

fn last_user(req: &Value) -> String {
    let m = req["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(m["role"], "user", "{m}");
    m["content"].as_str().unwrap_or("").to_string()
}

fn file_wake(fires: u32) -> Value {
    json!({ "call": "wake", "args": {
        "action": "create", "kind": "file", "path": "watched.txt", "every": "200ms", "fires": fires,
        "note": "look at watched.txt"
    } })
}

#[test]
fn an_ephemeral_wake_fires_at_a_turn_boundary_and_its_last_fire_ends_it() {
    let env = Env::new(
        "wake-tool-fire",
        json!({ "steps": [
            file_wake(1),
            { "call": "shell", "args": { "command": "echo changed > watched.txt" } },
            { "text": "set; waiting" },
            { "text": "woken" }
        ] }),
    );
    env.config(QUIET);
    std::fs::write(env.work.join("watched.txt"), "before\n").unwrap();
    let out = env.run(&["run", "--json", "--no-learn", "tell me when watched.txt changes"]);
    assert!(out.status.success(), "{}", text(&out));

    let reqs = env.requests();
    assert_eq!(reqs.len(), 4, "{}", text(&out));
    assert!(tool_names(&reqs[0]).contains(&"wake".to_string()), "initial = [\"wakes\"] offers the tool");
    let handle = last_tool_result(&reqs[1]);
    assert!(handle.contains("wake w1 set as job j1") && handle.contains("ends with this process"), "{handle}");
    // The fire is its own turn: a job of kind wake whose output is the fenced
    // event, untrusted because a file's name is data, with the model's note.
    let body = last_user(&reqs[3]);
    assert!(body.contains(r#"<job id="j1" kind="wake" status="completed""#), "{body}");
    assert!(body.contains(r#"kind="file" untrusted="true""#) && body.contains("watched.txt"), "{body}");
    assert!(body.contains("look at watched.txt"), "{body}");
    assert!(body.contains("that was wake w1's last fire; it is gone"), "{body}");

    let end = rows(&env, "job_end");
    assert_eq!(end.len(), 1, "one fire, no successor job");
    assert_eq!((end[0].payload["kind"].as_str(), end[0].payload["status"].as_str()), (Some("wake"), Some("completed")));
    assert_eq!(rows(&env, "jobs_delivered")[0].payload["ids"], json!(["j1"]));
}

#[test]
fn a_wake_with_fires_left_hands_over_and_remove_stops_it_without_waking() {
    let env = Env::new(
        "wake-tool-handover",
        json!({ "steps": [
            file_wake(3),
            { "call": "shell", "args": { "command": "echo one > watched.txt" } },
            { "text": "set" },
            { "call": "wake", "args": { "action": "list" } },
            { "call": "wake", "args": { "action": "remove", "id": "w1" } },
            { "text": "removed" }
        ] }),
    );
    env.config(QUIET);
    std::fs::write(env.work.join("watched.txt"), "before\n").unwrap();
    let out = env.run(&["run", "--json", "--no-learn", "watch it"]);
    assert!(out.status.success(), "{}", text(&out));

    let reqs = env.requests();
    assert_eq!(reqs.len(), 6, "{}", text(&out));
    let fired = last_user(&reqs[3]);
    assert!(fired.contains("wake w1 is still set as job j2: 2 more fires"), "{fired}");
    let listed = last_tool_result(&reqs[4]);
    assert!(listed.contains("w1 · file watched.txt · 2 fires left") && listed.contains("job j2"), "{listed}");
    assert!(last_tool_result(&reqs[5]).contains("wake w1 removed"));
    // j2 was cancelled by the remove: journaled, never delivered, and the run
    // ended instead of waiting out the wake's 30 minutes.
    let ends: Vec<(String, String)> = rows(&env, "job_end")
        .iter()
        .map(|r| (r.payload["id"].as_str().unwrap().into(), r.payload["status"].as_str().unwrap().into()))
        .collect();
    assert_eq!(ends, [("j1".into(), "completed".into()), ("j2".into(), "cancelled".into())]);
    let delivered: Vec<Value> = rows(&env, "jobs_delivered").iter().map(|r| r.payload["ids"].clone()).collect();
    assert_eq!(delivered, [json!(["j1"])]);
}

#[test]
fn an_ephemeral_wake_does_not_survive_the_process() {
    let env = Env::new(
        "wake-tool-restart",
        json!({ "steps": [
            file_wake(5),
            { "text": "set; waiting" },
            { "text": "resumed, nothing to do" }
        ] }),
    );
    env.config(QUIET);
    std::fs::write(env.work.join("watched.txt"), "before\n").unwrap();
    let mut c = std::process::Command::new(construct());
    c.args(["run", "--no-learn", "watch it"]).current_dir(&env.work);
    for (k, v) in env.env() {
        if v.is_empty() {
            c.env_remove(k);
        } else {
            c.env(k, v);
        }
    }
    let mut run = c.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
    // The first turn ended and the run is waiting on the wake's job.
    let end = Instant::now() + Duration::from_millis(budget(15_000));
    while !rows(&env, "turn_end").len().eq(&1) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(rows(&env, "turn_end").len(), 1, "the first turn never ended");
    let sent = std::process::Command::new("kill").args(["-INT", &run.id().to_string()]).status().unwrap();
    assert!(sent.success());
    let waited = Instant::now();
    run.wait().unwrap();
    assert!(waited.elapsed().as_secs() < budget(30), "construct kept running after Ctrl-C");
    assert_eq!(rows(&env, "job_end")[0].payload["status"], "cancelled");

    // A new process on the same session: changing the file wakes nobody, and
    // the run ends after its one turn instead of waiting on a wake.
    let id = env.sessions().pop().unwrap();
    std::fs::write(env.work.join("watched.txt"), "after\n").unwrap();
    let out = env.run(&["--resume", &id, "run", "--no-learn", "anything?"]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(env.requests().len(), 3, "{}", text(&out));
    assert_eq!(rows(&env, "job_start").len(), 1, "no wake job started again");
    assert!(rows(&env, "jobs_delivered").is_empty());
}

#[test]
fn a_persistent_wake_nobody_approves_writes_nothing() {
    let env = Env::new(
        "wake-tool-persist-headless",
        json!({ "steps": [
            { "call": "wake", "args": {
                "action": "create", "persistent": true, "name": "nightly", "kind": "timer", "every": "24h"
            } },
            { "text": "could not" }
        ] }),
    );
    env.config(QUIET);
    let before = std::fs::read_to_string(env.home.join("config.toml")).unwrap();
    let out = env.run(&["run", "--json", "--no-learn", "check every night"]);
    assert!(out.status.success(), "{}", text(&out));
    let result = last_tool_result(&env.requests()[1]);
    assert!(result.contains("was not approved, so nothing was written"), "{result}");
    assert_eq!(std::fs::read_to_string(env.home.join("config.toml")).unwrap(), before);
    let ops = rows(&env, "operation");
    assert_eq!(ops.len(), 1);
    assert_eq!(
        (ops[0].payload["operation"].as_str(), ops[0].payload["decision"].as_str()),
        (Some("wake.persist"), Some("deny"))
    );
    assert!(rows(&env, "job_start").is_empty(), "a refused persistent wake starts nothing either");
}

#[test]
fn a_persistent_wake_approved_in_a_running_watch_activates_without_restart() {
    let env = Env::new(
        "wk-live",
        json!({ "steps": [
            { "call": "wake", "args": {
                "action": "create", "persistent": true, "name": "filewatch", "kind": "file",
                "path": "watched.txt", "every": "200ms", "note": "live file wake"
            } },
            { "text": "persistent wake recorded" },
            { "text": "live wake fired" }
        ] }),
    );
    env.config(
        "[learn]\nenabled = false\n[permissions]\nallow = [\"op:wake.persist\"]\n[tools]\ninitial = [\"wakes\"]\n\
         [[wakes]]\nname = \"ask\"\nkind = \"cli\"\nsession = \"dedicated\"\nprompt = \"Set the persistent file wake.\"\n",
    );
    std::fs::write(env.work.join("watched.txt"), "before\n").unwrap();
    let w = watch(&env);
    emit(&env, &["ask"]);
    wait_rows(&env, "turn_end", 1);
    let config = std::fs::read_to_string(env.home.join("config.toml")).unwrap();
    assert!(config.contains("name = \"filewatch\""), "{config}");

    // The running watcher knows the new trigger on its socket without a restart.
    let printed = emit(&env, &["filewatch", "--summary", "emitted live"]);
    assert!(printed.contains("to filewatch"), "{printed}");
    wait_rows(&env, "turn_end", 2);
    stop(&env, w);

    let reqs = env.requests();
    assert_eq!(reqs.len(), 3, "{}", std::fs::read_to_string(env.dir.join("watch.err")).unwrap_or_default());
    let result = last_tool_result(&reqs[1]);
    assert!(result.contains("running watcher activated it now"), "{result}");
    let live = last_user(&reqs[2]);
    assert!(
        live.contains(r#"source="filewatch""#) && live.contains("emitted live"),
        "the new trigger woke its own session: {live}"
    );
    assert_eq!(rows(&env, "turn_end").len(), 2);
}

#[test]
fn approving_a_persistent_wake_adds_that_entry_to_config() {
    let env = Env::new(
        "wake-tool-persist-approve",
        json!({ "steps": [
            { "call": "wake", "args": {
                "action": "create", "persistent": true, "name": "nightly", "kind": "timer", "every": "24h",
                "note": "check CI"
            } },
            { "text": "wake added" }
        ] }),
    );
    env.config(QUIET);
    let mut driver = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        110,
        34,
    )
    .unwrap();
    let script = format!(
        "wait \"ask construct\" {}\ntype check CI every night\nkey enter\nwait \"PERMISSION\" {}\nwait \"Keeps a wake past this session\" {}\nwait \"wake.persist (nightly)\" {}\nsleep 600\ntype y\nwait \"wake added\" {}\n",
        budget(3000),
        budget(8000),
        budget(8000),
        budget(8000),
        budget(8000)
    );
    let mut log = Vec::new();
    if let Err(e) = drive::run_script(&mut driver, &script, &mut log) {
        panic!("{e:#}\n{}", String::from_utf8_lossy(&log));
    }
    driver.send(b"/quit\r").unwrap();

    let ops = rows(&env, "operation");
    assert_eq!((ops.len(), ops[0].payload["decision"].as_str()), (1, Some("once")));
    // The entry the user saw is the entry written, after what was there.
    let config = std::fs::read_to_string(env.home.join("config.toml")).unwrap();
    assert!(config.starts_with(QUIET), "{config}");
    assert!(
        config.contains("[[wakes]]\nname = \"nightly\"\nkind = \"timer\"\nevery = \"24h\"")
            && config.contains("prompt = \"check CI\""),
        "{config}"
    );
    assert!(ops[0].payload["detail"].as_str().unwrap().contains("name = \"nightly\""));
    // It loads as config: a second process reads it back without complaint.
    let out = env.run(&["manifest"]);
    assert!(out.status.success(), "{}", text(&out));
}
