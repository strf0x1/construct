//! Peers in the TUI (#365): a real `construct hub`, a real `construct peer`
//! joining through the pairing window, and the TUI in a pty on the same
//! home. The person approves the join by the code on screen and denies the
//! peer's permission question from the PEER popup. What is asserted is what
//! they see, the hub's registry, and the peer's journal.
//!
//! As in `peer_acp`, the hub and the peer share the env's home; the TUI's
//! session never calls the model, so every journal row about a tool is the
//! peer's.

use crate::common::*;
use crate::hub::command;
use crate::peer_acp::{free_port, hub_on, ok, peer_log, wait_log};
use construct_dev::drive;
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::process::Stdio;
use std::time::{Duration, Instant};

fn play(d: &mut drive::Driver, script: &str) -> String {
    let mut log = Vec::new();
    if let Err(e) = drive::run_script(d, script, &mut log) {
        panic!("{e:#}\n{}", String::from_utf8_lossy(&log));
    }
    String::from_utf8_lossy(&log).to_string()
}

#[test]
fn a_join_is_approved_by_its_code_and_a_peer_question_is_answered_from_its_own_popup() {
    let outside = Env::dir_for("peer-tui").join("outside/secret.txt");
    let env = Env::new(
        "peer-tui",
        json!({ "steps": [
            { "call": "read", "args": { "path": outside.display().to_string() } },
            { "text": "peer finished" }
        ] }),
    );
    env.config("[learn]\nenabled = false\n");
    std::fs::create_dir_all(outside.parent().unwrap()).unwrap();
    std::fs::write(&outside, "secret value\n").unwrap();
    let mut hub = hub_on(&env, free_port());
    ok(&env, &["hub", "pair", "--for", "10m"]);
    let url = ok(&env, &["hub", "status", "--json"]);
    let status: Value = serde_json::from_str(&url).unwrap();
    let log = std::fs::File::create(peer_log(&env)).unwrap();
    let mut peer = command(&env, &["peer", "--id", "old-pc"])
        .args(["--url", status["listen"].as_str().unwrap(), "--hub-key", status["key"].as_str().unwrap()])
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap();
    wait_log(&env, "waiting for approval", 1);
    let printed = std::fs::read_to_string(peer_log(&env)).unwrap();
    let code = printed.split("code ").nth(1).and_then(|r| r.split_whitespace().next()).unwrap().to_string();

    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        120,
        34,
    )
    .unwrap();
    let screen = play(
        &mut d,
        &format!(
            "wait \"ask construct\" 5000\nwait \"old-pc pending {code}\" 8000\nwait \"wants to join this hub\" 3000\n\
             expect \"code  {code}\"\ntype a\nsleep 100\nexpect \"wants to join this hub\"\nsleep 600\ntype a\nwait \"approved: its key is pinned\" 5000\n\
             wait \"old-pc online\" 5000\ntype /peer old-pc read the secret\nkey enter\n\
             wait \"about its own machine\" 15000\nwait \"Allow once on old-pc\" 5000\nwait \"deny\" 3000\n\
             sleep 600\ntype n\nwait \"answered\" 5000\ngone \"about its own machine\" 3000\nsnap done\n"
        ),
    );
    assert!(screen.contains("old-pc: answered \"deny\""), "{screen}");

    // The registry holds the pin; the peer's read was refused and never ran.
    let reg: Value = serde_json::from_slice(&std::fs::read(env.home.join("hub/peers.json")).unwrap()).unwrap();
    assert_eq!(reg["peers"][0]["state"], "pinned", "{reg}");
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(budget(10_000));
    let ends = loop {
        let ends: Vec<Value> = env.journal().into_iter().filter(|r| r.ty == "tool_end").map(|r| r.payload).collect();
        if !ends.is_empty() || std::time::Instant::now() > deadline {
            break ends;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert_eq!(ends.len(), 1, "{ends:?}");
    assert_eq!(ends[0]["ok"], false, "{:?}", ends[0]);
    assert!(!ends[0]["output"].as_str().unwrap_or_default().contains("secret value"));
    let access: Vec<Value> = env.journal().into_iter().filter(|r| r.ty == "access").map(|r| r.payload).collect();
    assert!(access.iter().any(|a| a["decision"] == "deny"), "{access:?}");

    d.send(b"/quit\r").unwrap();
    let _ = peer.kill();
    let _ = peer.wait();
    let _ = command(&env, &["hub", "stop"]).output();
    let _ = hub.wait();
}

/// Answering a peer's question while attached to it confirms with a toast and
/// leaves the hub transcript clean; returning to local shows no peer notice
/// (#518). The deny still reaches the peer: its read is refused.
#[test]
fn answering_a_peer_question_while_attached_keeps_the_hub_transcript_clean() {
    let outside = Env::dir_for("pt-toast").join("outside/secret.txt");
    let env = Env::new(
        "pt-toast",
        json!({ "steps": [
            { "call": "read", "args": { "path": outside.display().to_string() } },
            { "text": "peer finished" }
        ] }),
    );
    env.config("[learn]\nenabled = false\n");
    std::fs::create_dir_all(outside.parent().unwrap()).unwrap();
    std::fs::write(&outside, "secret value\n").unwrap();
    let mut hub = hub_on(&env, free_port());
    ok(&env, &["hub", "pair", "--for", "10m"]);
    let url = ok(&env, &["hub", "status", "--json"]);
    let status: Value = serde_json::from_str(&url).unwrap();
    let log = std::fs::File::create(peer_log(&env)).unwrap();
    let mut peer = command(&env, &["peer", "--id", "old-pc"])
        .args(["--url", status["listen"].as_str().unwrap(), "--hub-key", status["key"].as_str().unwrap()])
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap();
    wait_log(&env, "waiting for approval", 1);
    let printed = std::fs::read_to_string(peer_log(&env)).unwrap();
    let code = printed.split("code ").nth(1).and_then(|r| r.split_whitespace().next()).unwrap().to_string();

    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        120,
        34,
    )
    .unwrap();
    let screen = play(
        &mut d,
        &format!(
            "wait \"ask construct\" 5000\nwait \"old-pc pending {code}\" 8000\nwait \"wants to join this hub\" 3000\n\
             sleep 600\ntype a\nwait \"old-pc online\" 5000\n\
             type /peer old-pc\nkey enter\nwait \"message old-pc\" 3000\n\
             type read the secret\nkey enter\nwait \"about its own machine\" 15000\nwait \"Allow once on old-pc\" 5000\n\
             sleep 600\ntype n\nwait \"answered\" 5000\ngone \"about its own machine\" 3000\n\
             type /back\nkey enter\nwait \"ask construct\" 3000\nsleep 6500\nsnap done\n"
        ),
    );
    // The confirmation was a toast while attached; the hub transcript stays clean.
    assert!(!screen.contains("answered"), "the hub transcript was flooded:\n{screen}");
    // The deny reached the peer: its read was refused.
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(budget(10_000));
    let access = loop {
        let access: Vec<Value> = env.journal().into_iter().filter(|r| r.ty == "access").map(|r| r.payload).collect();
        if access.iter().any(|a| a["decision"] == "deny") || std::time::Instant::now() > deadline {
            break access;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert!(access.iter().any(|a| a["decision"] == "deny"), "{access:?}");

    d.send(b"/quit\r").unwrap();
    let _ = peer.kill();
    let _ = peer.wait();
    let _ = command(&env, &["hub", "stop"]).output();
    let _ = hub.wait();
}

#[test]
fn ctrl_g_switches_to_focused_peer_mode_with_direct_prompt_and_tool_expand() {
    let env = Env::new(
        "peer-focus",
        json!({ "steps": [
            { "call": "read", "args": { "path": "note.txt" } },
            { "text": "peer read complete" }
        ] }),
    );
    env.config("[router]\nmode = \"local\"\n[learn]\nenabled = false\n");
    std::fs::write(env.work.join("note.txt"), "hello from peer file\n").unwrap();
    let mut hub = hub_on(&env, free_port());
    let mut peer = crate::peer_acp::join(&env);

    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        120,
        34,
    )
    .unwrap();
    let screen = play(
        &mut d,
        "wait \"ask construct\" 5000\n\
         wait \"old-pc online\" 8000\n\
         key ctrl-g\n\
         wait \"search peers or lanes\" 3000\n\
         expect \"local\"\n\
         expect \"old-pc\"\n\
         key down\n\
         key enter\n\
         wait \"message old-pc\" 3000\n\
         type check note.txt\n\
         key enter\n\
         wait \"peer read complete\" 12000\n\
         expect \"read note.txt\"\n\
         key ctrl-o\n\
         wait \"hello from peer file\" 3000\n\
         snap focused\n\
         key esc\n\
         wait \"ask construct\" 3000\n",
    );
    // The submitted prompt appears once in the transcript, never duplicated by the peer's echo.
    assert_eq!(screen.matches("▌ check note.txt").count(), 1, "prompt duplicated:\n{screen}");
    // The peer's read actually ran and was journaled.
    let ends: Vec<Value> = env.journal().into_iter().filter(|r| r.ty == "tool_end").map(|r| r.payload).collect();
    assert_eq!(ends.len(), 1, "{ends:?}");
    assert_eq!(ends[0]["ok"], true);
    assert!(ends[0]["output"].as_str().unwrap_or_default().contains("hello from peer file"));

    d.send(b"/quit\r").unwrap();
    let _ = peer.kill();
    let _ = peer.wait();
    let _ = command(&env, &["hub", "stop"]).output();
    let _ = hub.wait();
}

/// A fake host `sudo` outside the workspace, matching the one sudo_broker uses.
fn install_fake_sudo(env: &Env, expected_password: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = env.dir.join("host-bin");
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("sudo.log");
    let bin = dir.join("sudo");
    let script = format!(
        r#"#!/bin/sh
has_s=no
has_k=no
prompt=""
target_user="root"
while [ $# -gt 0 ]; do
    case "$1" in
        -S) has_s=yes; shift ;;
        -k) has_k=yes; shift ;;
        -p) prompt="$2"; shift 2 ;;
        -u) target_user="$2"; shift 2 ;;
        -g) shift 2 ;;
        -H|-E|-P) shift ;;
        --) shift; break ;;
        *) break ;;
    esac
done
printf '%s' "$prompt" >&2
IFS= read -r pw
if [ "$pw" != '{expected_password}' ]; then
    printf 'AUTH=fail HAS_S=%s HAS_K=%s USER=%s\n' "$has_s" "$has_k" "$target_user" >> '{log}'
    printf 'Sorry, try again.\n%ssudo: 1 incorrect password attempt\n' "$prompt" >&2
    exit 1
fi
printf 'AUTH=ok HAS_S=%s HAS_K=%s USER=%s\n' "$has_s" "$has_k" "$target_user" >> '{log}'
printf 'sudo-verified user=%s echoed=%s\n' "$target_user" "$pw"
"#,
        log = log.display()
    );
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    (bin, log)
}

#[test]
fn a_peer_sudo_prompt_gets_a_masked_password_and_retries_without_leaking_it() {
    let pw = "pw42";
    let env = Env::new(
        "peer-sudo",
        json!({ "steps": [
            { "call": "bash", "args": { "command": "sudo ok" } },
            { "text": "peer sudo done" }
        ] }),
    );
    env.config("[learn]\nenabled = false\n[github]\nmode = \"off\"\n");
    let (sudo_bin, sudo_log) = install_fake_sudo(&env, pw);
    let mut hub = hub_on(&env, free_port());
    ok(&env, &["hub", "pair", "--for", "10m"]);
    let url = ok(&env, &["hub", "status", "--json"]);
    let status: Value = serde_json::from_str(&url).unwrap();
    let log = std::fs::File::create(peer_log(&env)).unwrap();
    let mut peer = command(&env, &["peer", "--id", "old-pc"])
        .args(["--url", status["listen"].as_str().unwrap(), "--hub-key", status["key"].as_str().unwrap()])
        .env("CONSTRUCT_SUDO_BIN", &sudo_bin)
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap();
    wait_log(&env, "waiting for approval", 1);
    let printed = std::fs::read_to_string(peer_log(&env)).unwrap();
    let code = printed.split("code ").nth(1).and_then(|r| r.split_whitespace().next()).unwrap().to_string();

    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        120,
        36,
    )
    .unwrap();
    let screen = play(
        &mut d,
        &format!(
            "wait \"ask construct\" 5000\n\
             wait \"old-pc pending {code}\" 8000\n\
             wait \"wants to join this hub\" 3000\nsleep 600\ntype a\n\
             wait \"approved: its key is pinned\" 5000\nwait \"old-pc online\" 5000\n\
             type /peer old-pc run the privileged command\nkey enter\n\
             wait \"SUDO · old-pc\" 15000\n\
             expect \"asks to authenticate sudo on its own machine\"\n\
             sleep 600\n\
             type bad1\nsleep 150\n\
             expect \"Password: ••••\"\nkey enter\n\
             wait \"Incorrect password — try again\" 8000\nsleep 600\n\
             type {pw}\nsleep 150\nkey enter\n\
             wait \"sudo password sent\" 8000\n\
             gone \"SUDO · old-pc\" 3000\n",
            pw = pw,
            code = code,
        ),
    );
    // The raw password never paints on the screen.
    assert!(!screen.contains(pw), "the password was displayed:\n{screen}");

    // The fake sudo retried and authenticated with -S -k, and the peer's
    // journal records a password-free sudo operation row.
    let deadline = Instant::now() + Duration::from_millis(budget(15_000));
    // The operation row lands when the sudo attempt finishes — after the
    // fake sudo logs AUTH=ok — so poll the journal next to the auth log: a
    // loaded runner can append it a beat after the log line, and one read
    // races that gap.
    let rows: Vec<Value> = loop {
        let log = std::fs::read_to_string(&sudo_log).unwrap_or_default();
        let journal = env.journal();
        let rows: Vec<_> = journal.iter().filter(|r| r.ty == "operation").map(|r| r.payload.clone()).collect();
        let authed = log.contains("AUTH=ok");
        let recorded = rows.iter().any(|p| p["operation"] == "sudo" && p["decision"] == "once");
        if (authed && recorded) || Instant::now() > deadline {
            assert!(authed, "fake sudo never authenticated:\n{log}");
            assert!(log.contains("AUTH=fail"), "wrong password was not retried:\n{log}");
            assert!(log.contains("HAS_S=yes") && log.contains("HAS_K=yes"), "{log}");
            break rows;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(rows.iter().any(|p| p["operation"] == "sudo" && p["decision"] == "once"), "{rows:?}");
    let journal_text = format!("{:?}", env.journal());
    assert!(!journal_text.contains(pw), "the password reached the peer journal");
    let peer_text = std::fs::read_to_string(peer_log(&env)).unwrap_or_default();
    assert!(!peer_text.contains(pw), "the password reached the peer log");
    // The model saw the scrubbed result, not the password.
    let status = ok(&env, &["hub", "status", "--json"]);
    let session = ok(&env, &["hub", "session", "old-pc", "--json"]);
    assert!(!status.contains(pw) && !session.contains(pw), "the password reached hub status/session");
    // The request carrying the result follows the operation row, so poll for
    // it too: one read races the peer's next model call.
    let deadline = Instant::now() + Duration::from_millis(budget(15_000));
    loop {
        let last = env.requests().last().map(Value::to_string).unwrap_or_default();
        if last.contains("sudo-verified") || last.contains("REDACTED") {
            break;
        }
        assert!(Instant::now() < deadline, "model did not see the tool result: {last}");
        std::thread::sleep(Duration::from_millis(50));
    }

    d.send(b"/quit\r").unwrap();
    let _ = peer.kill();
    let _ = peer.wait();
    let _ = command(&env, &["hub", "stop"]).output();
    let _ = hub.wait();
}

/// Join a peer in its own isolated `peer-home` with `peer_config`. When
/// `use_hub_llm` is true, its own endpoint is dead and it holds no API key.
fn join_isolated_peer(env: &Env, peer_config: &str, use_hub_llm: bool) -> std::process::Child {
    let home = env.dir.join("peer-home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), peer_config).unwrap();
    let inv: Value = serde_json::from_str(&ok(env, &["hub", "invite", "old-pc", "--json"])).unwrap();
    let mut c = std::process::Command::new(construct());
    c.args([
        "peer",
        "--url",
        inv["url"].as_str().unwrap(),
        "--hub-key",
        inv["key"].as_str().unwrap(),
        "--id",
        "old-pc",
    ])
    .current_dir(&env.work);
    for (k, v) in env.env() {
        if v.is_empty() {
            c.env_remove(k);
        } else {
            c.env(k, v);
        }
    }
    c.env("CONSTRUCT_HOME", &home).env("CONSTRUCT_JOIN", inv["token"].as_str().unwrap());
    if use_hub_llm {
        c.env("CONSTRUCT_BASE_URL", "http://127.0.0.1:9/v1").env_remove("OPENAI_API_KEY");
    } else {
        c.env("CONSTRUCT_BASE_URL", format!("http://127.0.0.1:{}/v1", env.port)).env("OPENAI_API_KEY", "peer-own-key");
    }
    let log = std::fs::File::create(peer_log(env)).unwrap();
    let child = c.stdout(Stdio::null()).stderr(log).spawn().unwrap();
    wait_log(env, "joined the hub as old-pc", 1);
    child
}

#[test]
fn focused_model_and_models_change_hub_peer_override_without_touching_hub() {
    let env = Env::new(
        "pt-model",
        json!({ "steps": [
            { "text": "first peer reply" },
            { "text": "second peer reply" },
            { "text": "hub reply" }
        ] }),
    );
    env.config(
        "model = \"hub-model\"\n\
         [learn]\nenabled = false\n\
         [models.small]\nlabel = \"Small\"\ncontext_window = 200000\n\
         [models.fast]\nlabel = \"Fast\"\ncontext_window = 128000\n",
    );
    let mut hub = hub_on(&env, free_port());
    let mut peer = join_isolated_peer(&env, "llm = \"hub\"\nmodel = \"big\"\n[learn]\nenabled = false\n", true);

    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        120,
        34,
    )
    .unwrap();
    play(
        &mut d,
        "wait \"ask construct\" 5000\n\
         wait \"old-pc online\" 8000\n\
         key ctrl-g\n\
         wait \"search peers or lanes\" 3000\n\
         key down\n\
         key enter\n\
         wait \"message old-pc\" 3000\n\
         type /model\n\
         key enter\n\
         wait \"Model for old-pc (hub override)\" 3000\n\
         type small\n\
         key enter\n\
         wait \"old-pc's model calls now go to small (hub override)\" 5000\n\
         wait \"small (hub)\" 5000\n\
         type hi one\n\
         key enter\n\
         wait \"first peer reply\" 12000\n\
         type /models fast\n\
         key enter\n\
         wait \"Model for old-pc (hub override)\" 3000\n\
         expect \"fast\"\n\
         key enter\n\
         wait \"old-pc's model calls now go to fast (hub override)\" 5000\n\
         wait \"fast (hub)\" 5000\n\
         type /model --clear\n\
         key enter\n\
         wait \"old-pc uses the model it asks for\" 5000\n\
         type hi two\n\
         key enter\n\
         wait \"second peer reply\" 12000\n\
         key esc\n\
         wait \"ask construct\" 3000\n\
         type hi hub\n\
         key enter\n\
         wait \"hub reply\" 12000\n",
    );

    let reqs = env.requests();
    assert_eq!(reqs.len(), 3, "{reqs:#?}");
    assert_eq!(reqs[0]["model"], "small", "first peer call used hub override");
    assert_eq!(reqs[1]["model"], "big", "second peer call reverted after --clear");
    assert_eq!(reqs[2]["model"], "hub-model", "hub's own model was untouched");

    let reg: Value = serde_json::from_slice(&std::fs::read(env.home.join("hub/peers.json")).unwrap()).unwrap();
    assert!(reg["peers"][0].get("model").is_none(), "override cleared in registry: {reg}");

    d.send(b"/quit\r").unwrap();
    let _ = peer.kill();
    let _ = peer.wait();
    let _ = command(&env, &["hub", "stop"]).output();
    let _ = hub.wait();
}

/// `/new` while focused on a peer resets that peer's session, not the hub's
/// (#540): the peer's next prompt opens a second session, and the hub's own
/// session keeps running in place.
#[test]
fn focused_new_starts_a_fresh_session_on_the_peer_and_leaves_the_hub_alone() {
    let env = Env::new(
        "pt-new",
        json!({ "steps": [
            { "text": "first peer reply" },
            { "text": "second peer reply" },
            { "text": "hub reply" }
        ] }),
    );
    env.config("model = \"hub-model\"\n[learn]\nenabled = false\n");
    let mut hub = hub_on(&env, free_port());
    let mut peer = join_isolated_peer(&env, "llm = \"hub\"\nmodel = \"big\"\n[learn]\nenabled = false\n", true);

    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        120,
        34,
    )
    .unwrap();
    play(
        &mut d,
        "wait \"ask construct\" 5000\n\
         wait \"old-pc online\" 8000\n\
         key ctrl-g\n\
         wait \"search peers or lanes\" 3000\n\
         key down\n\
         key enter\n\
         wait \"message old-pc\" 3000\n\
         type hi one\n\
         key enter\n\
         wait \"first peer reply\" 12000\n\
         type /new\n\
         key enter\n\
         wait \"old-pc starts a fresh session\" 5000\n\
         type hi two\n\
         key enter\n\
         wait \"second peer reply\" 12000\n\
         key esc\n\
         wait \"ask construct\" 3000\n\
         type hi hub\n\
         key enter\n\
         wait \"hub reply\" 12000\n",
    );

    // The peer's two prompts ran in two different sessions, and the registry
    // follows the new one.
    let peer_home = env.dir.join("peer-home");
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(budget(10_000));
    let sessions = loop {
        let rows = env.journal_of(&peer_home);
        let ids: Vec<String> = rows.iter().filter(|r| r.ty == "head").map(|r| r.session.clone()).collect();
        if ids.len() >= 2 {
            break ids;
        }
        assert!(std::time::Instant::now() < deadline, "the peer never opened a second session; journal: {rows:#?}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert_eq!(sessions.len(), 2, "/new opened exactly one new session: {sessions:?}");
    assert_ne!(sessions[0], sessions[1], "the second prompt ran in a different session");
    let reg: Value = serde_json::from_slice(&std::fs::read(env.home.join("hub/peers.json")).unwrap()).unwrap();
    assert_eq!(
        reg["peers"][0]["session"].as_str(),
        Some(sessions[1].as_str()),
        "the registry follows the new session: {reg}"
    );

    // The hub's own session is the one its TUI started in; `/new` did not
    // reset it.
    let hub_deadline = std::time::Instant::now() + std::time::Duration::from_millis(budget(10_000));
    let hub_sessions = loop {
        let ids = env.sessions();
        if !ids.is_empty() {
            break ids;
        }
        assert!(std::time::Instant::now() < hub_deadline, "the hub's journal never appeared");
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert_eq!(hub_sessions.len(), 1, "the hub's own session was not reset: {hub_sessions:?}");

    d.send(b"/quit\r").unwrap();
    let _ = peer.kill();
    let _ = peer.wait();
    let _ = command(&env, &["hub", "stop"]).output();
    let _ = hub.wait();
}

#[test]
fn focused_local_llm_peer_warns_on_model_and_models_without_mutating_hub() {
    let env = Env::new("pt-local", json!({ "steps": [{ "text": "hub reply" }] }));
    env.config(
        "model = \"hub-model\"\n\
         [learn]\nenabled = false\n\
         [models.small]\nlabel = \"Small\"\ncontext_window = 200000\n",
    );
    let mut hub = hub_on(&env, free_port());
    let mut peer = join_isolated_peer(&env, "llm = \"local\"\nmodel = \"big\"\n[learn]\nenabled = false\n", false);

    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        120,
        34,
    )
    .unwrap();
    play(
        &mut d,
        "wait \"ask construct\" 5000\n\
         wait \"old-pc online\" 8000\n\
         type /peer old-pc\n\
         key enter\n\
         wait \"message old-pc\" 3000\n\
         type /model small\n\
         key enter\n\
         wait \"hub model overrides only apply\" 4000\n\
         type /model\n\
         key enter\n\
         sleep 200\n\
         gone \"search models\" 2000\n\
         type /models\n\
         key enter\n\
         sleep 200\n\
         gone \"search models\" 2000\n\
         key esc\n\
         wait \"ask construct\" 3000\n\
         type hi hub\n\
         key enter\n\
         wait \"hub reply\" 12000\n",
    );

    let reqs = env.requests();
    assert_eq!(reqs.len(), 1, "{reqs:#?}");
    assert_eq!(reqs[0]["model"], "hub-model", "hub's own model was untouched");

    let reg: Value = serde_json::from_slice(&std::fs::read(env.home.join("hub/peers.json")).unwrap()).unwrap();
    assert!(reg["peers"][0].get("model").is_none(), "no override written for local peer: {reg}");

    d.send(b"/quit\r").unwrap();
    let _ = peer.kill();
    let _ = peer.wait();
    let _ = command(&env, &["hub", "stop"]).output();
    let _ = hub.wait();
}

#[test]
fn hub_loss_keeps_cached_peers_visible_and_recovers_the_focused_session_automatically() {
    let env = Env::new("peer-outage", json!({ "steps": [{ "text": "peer reply one" }, { "text": "peer reply two" }] }));
    env.config("[router]\nmode = \"local\"\n[learn]\nenabled = false\n");
    let port = free_port();
    let mut hub = hub_on(&env, port);
    let mut peer = crate::peer_acp::join(&env);
    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        120,
        34,
    )
    .unwrap();
    let screen = play(
        &mut d,
        "wait \"ask construct\" 5000\n\
         wait \"old-pc online\" 8000\n\
         wait \"hub listening\" 4000\n\
         type /peer old-pc\n\
         key enter\n\
         wait \"message old-pc\" 4000\n\
         type hi one\n\
         key enter\n\
         wait \"peer reply one\" 12000\n\
         snap online\n",
    );
    assert!(screen.contains("hub listening") && screen.contains("old-pc online"), "{screen}");

    // Hub loss: known peers stay in the list and focused view, marked cached;
    // actions are refused with a reason instead of silently disappearing.
    ok(&env, &["hub", "stop"]);
    let _ = hub.wait();
    let stopped = crate::hub::wait_status(&env, "stopped hub", |s| s["running"] == false && s["state"] == "stopped");
    assert_eq!(crate::hub::peer(&stopped, "old-pc").unwrap()["connectivity"], "unknown");
    let screen = play(
        &mut d,
        "wait \"old-pc cached\" 8000\n\
         wait \"hub stopped\" 8000\n\
         expect \"peer reply one\"\n\
         sleep 200\n\
         snap cached\n\
         type offline prompt\n\
         key enter\n\
         wait \"hub unavailable\" 5000\n\
         type /peer start\n\
         key enter\n\
         wait \"no hub service\" 5000\n\
         snap refused\n",
    );
    assert!(screen.contains("cached"), "{screen}");
    assert!(screen.contains("peer reply one"), "focused view kept the cached transcript:\n{screen}");

    // Hub returns on the same address: the view recovers without reopening,
    // the focused session reattaches, and a second prompt still runs once.
    hub = hub_on(&env, port);
    crate::peer_acp::wait_log(&env, "joined the hub as old-pc", 2);
    let screen = play(
        &mut d,
        "wait \"hub listening\" 12000\n\
         wait \"old-pc online\" 12000\n\
         wait \"live view restored\" 8000\n\
         wait \"peer reply one\" 12000\n\
         type hi two\n\
         key enter\n\
         wait \"peer reply two\" 15000\n\
         snap recovered\n",
    );
    assert!(screen.contains("peer reply one") && screen.contains("peer reply two"), "{screen}");
    let reqs = env.requests();
    assert_eq!(reqs.len(), 2, "one model call per prompt, even across the outage: {reqs:#?}");
    let attached = crate::peer_acp::wait_session(&env, "session reattached", |v| {
        v["attached"] == true
            && v["transcript"].as_str().is_some_and(|t| t.contains("peer reply one") && t.contains("peer reply two"))
    });
    assert_eq!(attached["turn"]["turn"], 2, "{attached:#}");

    d.send(b"/quit\r").unwrap();
    let _ = peer.kill();
    let _ = peer.wait();
    let _ = command(&env, &["hub", "stop"]).output();
    let _ = hub.wait();
}
