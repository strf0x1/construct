//! Parent-death lifeline (#449): a hub or peer spawned with a lifeline
//! exits gracefully when the spawner drops the write end — the same EOF a
//! `SIGKILL`ed owner produces — and releases what it held. A hub or peer
//! spawned without one is unaffected (every other hub/peer test).

use crate::common::*;
use crate::hub::{command, spawn_hub, status, wait_status};
use serde_json::{Value, json};
use std::process::Stdio;
use std::time::{Duration, Instant};

fn exits(mut child: Spawned) -> std::process::ExitStatus {
    let deadline = Instant::now() + Duration::from_millis(budget(10_000));
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        assert!(Instant::now() < deadline, "the process did not exit on lifeline EOF");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn hub_exits_on_lifeline_eof_and_releases_its_lock() {
    let env = Env::new("lifeline-hub", json!({"steps": []}));
    let mut hub = spawn_hub(&env);
    wait_status(&env, "the hub to run", |s| s["running"] == true);
    hub.drop_lifeline();
    assert!(exits(hub).success(), "hub should exit cleanly on lifeline EOF");
    assert_eq!(status(&env)["running"], false);
    // The instance lock went with the process: a fresh hub starts at once.
    let mut again = spawn_hub(&env);
    wait_status(&env, "the restarted hub to run", |s| s["running"] == true);
    let _ = again.kill();
    let _ = again.wait();
}

#[test]
fn peer_exits_on_lifeline_eof_after_joining() {
    // Short name: the hub socket path must stay under 103 bytes on macOS.
    let env = Env::new("lifeline-p", json!({"steps": []}));
    let mut hub = spawn_hub(&env);
    let s = wait_status(&env, "the hub to run", |s| s["running"] == true);
    let inv: Value =
        serde_json::from_str(&text(&command(&env, &["hub", "invite", "old-pc", "--json"]).output().unwrap())).unwrap();
    let log = std::fs::File::create(env.dir.join("peer.stderr")).unwrap();
    let mut c = command(
        &env,
        &["peer", "--url", s["listen"].as_str().unwrap(), "--hub-key", s["key"].as_str().unwrap(), "--id", "old-pc"],
    );
    c.env("CONSTRUCT_JOIN", inv["token"].as_str().unwrap()).stdout(Stdio::null()).stderr(log);
    let mut peer = Spawned::spawn(c);
    let deadline = Instant::now() + Duration::from_millis(budget(10_000));
    loop {
        let log = std::fs::read_to_string(env.dir.join("peer.stderr")).unwrap_or_default();
        if log.contains("joined the hub as old-pc") {
            break;
        }
        assert!(Instant::now() < deadline, "peer never joined:\n{log}");
        std::thread::sleep(Duration::from_millis(50));
    }
    peer.drop_lifeline();
    assert!(exits(peer).success(), "peer should exit cleanly on lifeline EOF");
    let _ = hub.kill();
    let _ = hub.wait();
}
