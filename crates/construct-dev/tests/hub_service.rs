//! Managed hubs (#528). Only the service manager and provider CLI are
//! stand-ins. Real hub and peer processes use the same home across crashes,
//! and the assertions read the control socket, session and installation.

use crate::common::*;
use crate::hub::{command, peer, spawn_hub, status, wait_status};
use crate::peer_acp::{free_port, join, ok, session, wait_session};
use serde_json::{Value, json};
use std::fs;
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::process::{Child, Command, Stdio};

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn setup(env: &Env) {
    let bin = env.dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    for name in ["launchctl", "systemctl", "tailscale"] {
        let script = if name == "tailscale" {
            "cat \"$HOME/provider\""
        } else {
            r#"echo "$*" >> "$HOME/calls"
case "$1" in
  print) if test -f "$HOME/unloading"; then
           rm "$HOME/unloading"
         else
           test -f "$HOME/loaded"
         fi;;
  bootstrap) touch "$HOME/loaded";;
  bootout) mv "$HOME/loaded" "$HOME/unloading";;
esac"#
        };
        let path = bin.join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn hub(env: &Env, args: &[&str]) -> Command {
    let mut c = command(env, &["hub"]);
    c.args(args)
        .env("PATH", format!("{}/bin:/usr/bin:/bin", env.dir.display()))
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("CONSTRUCT_HUB_LISTEN")
        .env("HOME", &env.dir);
    c
}

fn run(env: &Env, args: &[&str]) -> String {
    let out = hub(env, args).output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", text(&out));
    text(&out)
}

fn managed(env: &Env) -> Process {
    let log = fs::File::create(env.dir.join("hub.stderr")).unwrap();
    let child = hub(env, &["--managed"])
        .env("CONSTRUCT_HUB_LISTEN", "0.0.0.0:9999")
        .stderr(log)
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    Process(child)
}

fn phase(env: &Env, name: &str) -> Value {
    wait_status(env, name, |s| s["readiness"]["phase"] == name)
}

#[test]
fn install_stop_start_and_remove_target_the_same_job_and_preserve_identity() {
    let env = Env::new("hub-job", json!({"steps":[]}));
    setup(&env);
    for bad in ["tailscale:0", "tailscale:bad", "ws://bad:433"] {
        let out = hub(&env, &["--install", "--listen", bad]).output().unwrap();
        assert!(!out.status.success());
    }
    assert!(!env.home.join("hub.key").exists());
    run(&env, &["--install", "--listen", "tailscale:9991"]);
    let key = status(&env)["key"].clone();
    assert!(key.is_string());
    let mac = cfg!(target_os = "macos");
    let dir = env.dir.join(if mac { "Library/LaunchAgents" } else { ".config/systemd/user" });
    let path = fs::read_dir(dir).unwrap().next().unwrap().unwrap().path();
    let job = fs::read_to_string(&path).unwrap();
    assert!(job.contains("--managed") && job.contains("CONSTRUCT_HOME"));
    assert!(job.contains(&env.home.canonicalize().unwrap().display().to_string()));
    assert!(!job.contains(key.as_str().unwrap()));
    assert_eq!(status(&env)["readiness"]["requested"], "tailscale:9991");
    fs::write(env.home.join("config.toml"), "broken = [").unwrap();
    assert_eq!(status(&env)["key"], key);
    run(&env, &["stop"]);
    assert!(!env.dir.join("unloading").exists());
    fs::remove_file(env.home.join("config.toml")).unwrap();
    run(&env, &["start"]);
    let calls = fs::read_to_string(env.dir.join("calls")).unwrap();
    let (enable, disable) = if mac { ("bootstrap gui/", "bootout gui/") } else { ("enable --now", "disable --now") };
    assert_eq!(calls.matches(enable).count(), 2, "{calls}");
    assert!(calls.contains(disable), "{calls}");
    run(&env, &["--uninstall"]);
    assert!(!path.exists());
    assert!(status(&env)["readiness"].is_null());
    assert_eq!(status(&env)["key"], key);
    run(&env, &["--uninstall"]);
}

#[test]
fn managed_hub_never_replaces_a_lost_or_changed_controller_key() {
    let env = Env::new("hub-identity", json!({"steps":[]}));
    setup(&env);
    run(&env, &["--install"]);
    let path = env.home.join("hub.key");
    fs::remove_file(&path).unwrap();
    for cmd in ["start", "--managed", "--install", "key"] {
        let out = hub(&env, &[cmd]).output().unwrap();
        assert!(!out.status.success() && text(&out).contains("restore"), "{}", text(&out));
        assert!(!path.exists());
    }
    construct_peer::keyfile::load_or_create(&path).unwrap();
    let out = hub(&env, &["--managed"]).output().unwrap();
    assert!(!out.status.success() && text(&out).contains("changed"), "{}", text(&out));
}

#[test]
fn a_tunnel_origin_recovers_from_an_occupied_port_without_claiming_route_health() {
    let env = Env::new("hub-bind", json!({"steps":[]}));
    setup(&env);
    let busy = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = busy.local_addr().unwrap();
    run(&env, &["--install", "--listen", &addr.to_string()]);
    let _hub = managed(&env);
    let s = phase(&env, "waiting");
    assert!(s["running"] == true && s["listen"].is_null());
    assert_eq!(s["state"], "retrying");
    assert_eq!(s["mode"], "managed");
    assert_eq!(s["intended_listen"], addr.to_string());
    assert_eq!(s["route"], "unknown");
    assert!(s["retry_at"].is_number());
    assert!(s["last_transition"].is_object());
    assert!(s["readiness"]["reason"].as_str().unwrap().contains("cannot bind"));
    assert!(s["readiness"]["retry_at"].is_number());
    let invite = hub(&env, &["invite", "early"]).output().unwrap();
    assert!(!invite.status.success() && text(&invite).contains("--url"));
    assert!(status(&env)["peers"].as_array().unwrap().is_empty());
    let second = hub(&env, &["--managed"]).output().unwrap();
    assert!(!second.status.success() && text(&second).contains("already running"));
    drop(busy);
    let up = phase(&env, "listening");
    assert_eq!(s["pid"], up["pid"]);
    assert_eq!(up["state"], "listening");
    assert_eq!(up["listen"], format!("ws://{addr}"));
    assert_eq!(up["bound_listen"], format!("ws://{addr}"));
    assert_eq!(up["readiness"]["route"], "unknown");
    assert_eq!(up["route"], "unknown");
    assert!(up["last_failure"].is_string(), "recovery keeps the recent failure: {up:#}");
    assert_eq!(up["last_transition"]["state"], "listening");
    assert_eq!(up["readiness"]["last_failure"], up["last_failure"]);
}

#[test]
fn offline_invites_preserve_the_service_address_and_reconfiguration_warns_existing_peers() {
    let env = Env::new("hub-address", json!({"steps":[]}));
    setup(&env);
    let port = free_port();
    let first = format!("127.0.0.1:{port}");
    run(&env, &["--install", "--listen", &first]);
    let stopped = status(&env);
    assert_eq!(stopped["state"], "no_peers", "an unused installation stays quiet and is not failed: {stopped:#}");
    run(&env, &["--install"]);
    let invite: Value = serde_json::from_str(&run(&env, &["invite", "early", "--json"])).unwrap();
    assert_eq!(invite["url"], format!("ws://{first}"));
    let live = managed(&env);
    phase(&env, "listening");
    let next = format!("127.0.0.1:{}", free_port());
    drop(live);
    run(&env, &["--install", "--listen", &next]);
    let _new = managed(&env);
    let s = phase(&env, "listening");
    assert_eq!(s["listen"], format!("ws://{next}"));
    assert_eq!(s["bound_listen"], format!("ws://{next}"));
    assert_eq!(s["readiness"]["previous_listen"], invite["url"]);
    assert!(s["address_warning"].as_str().unwrap().contains("update peers"), "{s:#}");
    let human = run(&env, &["status"]);
    assert!(human.contains("update peers") && !human.to_lowercase().contains("re-pair"), "{human}");
    assert!(peer(&s, "early").is_some());
}

#[test]
fn provider_late_lost_and_restored_then_crash_rejoins_the_same_peer_session() {
    let env = Env::new("hub-recover", json!({"steps":[{"text":"done"}]}));
    setup(&env);
    let port = free_port();
    let provider = env.dir.join("provider");
    let ready = r#"{"BackendState":"Running","Self":{"TailscaleIPs":["127.0.0.1"]}}"#;
    fs::write(&provider, r#"{"BackendState":"NeedsLogin"}"#).unwrap();
    run(&env, &["--install", "--listen", &format!("tailscale:{port}")]);
    let first = managed(&env);
    let s = phase(&env, "waiting");
    assert_eq!(s["readiness"]["route"], "provider_unavailable");
    assert_eq!(s["state"], "waiting_provider");
    assert_eq!(s["route"], "provider_unavailable");
    assert_eq!(s["intended_listen"], format!("tailscale:{port}"));
    assert!(s["retry_at"].is_number());
    let human = run(&env, &["status"]);
    assert!(human.contains("tailscale up") && human.contains("waiting for connection provider"), "{human}");
    fs::write(&provider, ready).unwrap();
    let up = phase(&env, "listening");
    assert_eq!(up["state"], "listening");
    assert_eq!(up["listen"], format!("ws://127.0.0.1:{port}"));
    assert_eq!(up["bound_listen"], format!("ws://127.0.0.1:{port}"));
    assert_eq!(up["readiness"]["route"], "provider_ready");
    assert_eq!(up["route"], "provider_ready");
    assert!(up["last_failure"].is_string(), "the provider failure stays visible after recovery: {up:#}");
    let _peer = Process(join(&env));
    ok(&env, &["hub", "prompt", "old-pc", "hello", "--wait"]);
    let sid = session(&env)["session"].clone();
    assert!(sid.is_string());
    fs::write(&provider, r#"{"BackendState":"Stopped"}"#).unwrap();
    let down = phase(&env, "waiting");
    assert!(down["listen"].is_null());
    assert_eq!(down["pid"], up["pid"]);
    fs::write(&provider, ready).unwrap();
    assert_eq!(phase(&env, "listening")["pid"], up["pid"]);
    drop(first);
    let _second = managed(&env);
    let back = wait_status(&env, "reconnected", |s| peer(s, "old-pc").is_some_and(|p| p["online"] == true));
    assert_eq!(back["key"], up["key"]);
    assert_eq!(peer(&back, "old-pc").unwrap()["state"], "pinned");
    wait_session(&env, "original session", |v| v["attached"] == true && v["session"] == sid);
    assert_eq!(env.requests().len(), 1);
}

#[test]
fn restart_restarts_loaded_bootstraps_unloaded_and_refuses_foreground() {
    let env = Env::new("hub-restart", json!({"steps": []}));
    setup(&env);
    let out = hub(&env, &["restart"]).output().unwrap();
    assert!(!out.status.success() && text(&out).contains("no hub service installed"), "{}", text(&out));

    let mut foreground = spawn_hub(&env);
    wait_status(&env, "foreground hub", |s| s["running"] == true);
    let out = hub(&env, &["restart"]).output().unwrap();
    assert!(
        !out.status.success() && text(&out).contains("stop the foreground hub before restarting the service"),
        "{}",
        text(&out)
    );
    run(&env, &["stop"]);
    let _ = foreground.wait();

    run(&env, &["--install", "--listen", &format!("127.0.0.1:{}", free_port())]);
    fs::write(env.home.join("config.toml"), "broken = [").unwrap();
    let key_out = run(&env, &["key"]);
    let key = key_out.trim();
    assert_eq!(key.len(), 64, "{key_out}");
    assert_eq!(status(&env)["key"], key);
    assert!(run(&env, &["restart"]).contains("hub: restarting"));
    let calls = fs::read_to_string(env.dir.join("calls")).unwrap();
    let needle = if cfg!(target_os = "macos") { "kickstart -k gui/" } else { "restart construct-hub-" };
    assert!(calls.contains(needle), "{calls}");

    run(&env, &["stop"]);
    assert!(run(&env, &["restart"]).contains("hub: restarting"));
    let calls = fs::read_to_string(env.dir.join("calls")).unwrap();
    if cfg!(target_os = "macos") {
        assert!(calls.matches("bootstrap gui/").count() >= 2, "{calls}");
    } else {
        assert_eq!(calls.matches("restart construct-hub-").count(), 2, "{calls}");
    }
    fs::remove_file(env.home.join("config.toml")).unwrap();
    let _hub = managed(&env);
    let s = phase(&env, "listening");
    assert_eq!(s["version"], env!("CARGO_PKG_VERSION"), "{s}");
    assert!(run(&env, &["status"]).contains(&format!("version: {}", env!("CARGO_PKG_VERSION"))));
}
