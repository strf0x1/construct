//! The ambient right-side rail (#517): wide terminals show configured MCP
//! servers, ephemeral wakes and a running watcher's wakes/scripts without a
//! background fill; enabling an MCP updates the rail and status line at once;
//! narrow terminals collapse it; `wake.sock` answers its status query.

use crate::common::*;
use crate::wakes::{emit, file, stop, watch};
use construct_dev::drive;
use serde_json::json;
use std::time::{Duration, Instant};

fn play(d: &mut drive::Driver, script: &str) -> String {
    let mut log = Vec::new();
    if let Err(e) = drive::run_script(d, script, &mut log) {
        panic!("{e:#}\n{}", String::from_utf8_lossy(&log));
    }
    String::from_utf8_lossy(&log).to_string()
}

fn wait_file(env: &Env, name: &str, needle: &str) {
    let deadline = Instant::now() + Duration::from_millis(budget(10_000));
    while !file(env, name).contains(needle) {
        assert!(Instant::now() < deadline, "no {needle:?} in {name}:\n{}", file(env, name));
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn script(env: &Env) {
    let dir = env.home.join("scripts").join("wakes");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("gate.js"),
        r#"
export const wake = { on: ["disk"] };
export function onEvent(event, ctx) {
  ctx.log("seen " + event.summary);
}
"#,
    )
    .unwrap();
}

const CONFIG: &str = "[learn]\nenabled = false\n\
[tools]\ninitial = [\"wakes\"]\n\
[[wakes]]\nname = \"lint-watch\"\nkind = \"timer\"\nevery = \"5m\"\n\
[[wakes]]\nname = \"disk\"\nkind = \"cli\"\nsession = \"dedicated\"\n";

#[test]
fn the_ambient_rail_shows_mcp_wakes_and_watch_scripts_and_hides_on_narrow() {
    let env = Env::new(
        "rail-e2e",
        json!({ "steps": [
            { "calls": [
                { "call": "enable_tools", "args": { "groups": ["mcp:calc"] } }
            ] },
            { "call": "wake", "args": {
                "action": "create", "kind": "timer", "every": "1h", "fires": 1, "note": "watch disk"
            } },
            { "text": "both are on" }
        ] }),
    );
    env.config(&format!(
        "{CONFIG}[mcp.calc]\ncommand = \"{}\"\nargs = [\"mcp-fake\"]\ndescription = \"calculator arithmetic add numbers\"\n",
        dev_bin().display()
    ));
    script(&env);
    let w = watch(&env);
    emit(&env, &["disk", "--summary", "noise"]);
    wait_file(&env, "watch.err", "seen noise");

    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        130,
        36,
    )
    .unwrap();
    let screen = play(
        &mut d,
        "wait \"ask construct\" 5000\n\
         wait \"○ calc\" 5000\n\
         wait \"lint-watch ×0\" 5000\n\
         wait \"gate ×1\" 5000\n\
         snap initial\n\
         expect-style \"○\" fg=#6e7696\n\
         type use calc\n\
         key enter\n\
         wait \"both are on\" 8000\n\
         wait \"● calc 2t\" 4000\n\
         wait \"mcp:calc\" 4000\n\
         wait \"w1 timer every 1h\" 4000\n\
         expect-style \"●\" fg=#9ece6a\n\
         snap wide\n\
         type /rail off\n\
         key enter\n\
         wait \"ambient rail off\" 3000\n\
         gone \"lint-watch\" 3000\n\
         gone \"● calc 2t\" 3000\n\
         snap rail-off\n\
         type /rail on\n\
         key enter\n\
         wait \"lint-watch\" 3000\n\
         resize 100 30\n\
         sleep 200\n\
         gone \"lint-watch\" 3000\n\
         gone \"● calc 2t\" 3000\n\
         wait \"both are on\" 3000\n\
         snap narrow\n",
    );
    assert!(screen.contains("● calc 2t") && screen.contains("lint-watch ×0"), "{screen}");
    assert!(screen.contains("gate ×1") && screen.contains("w1 timer every 1h"), "{screen}");
    d.kill();

    // The MCP really started through enable_tools, reaching the next request,
    // and the enable_tools row carries the group label the status bar used.
    let reqs = env.requests();
    assert!(tool_names(&reqs[2]).contains(&"mcp__calc__add".to_string()), "MCP tools reached the next step");
    let ends: Vec<_> = env.journal().into_iter().filter(|r| r.ty == "tool_end").collect();
    let enable = ends.iter().find(|r| r.payload["name"] == "enable_tools").expect("enable_tools row");
    assert_eq!(enable.payload["data"]["groups"], json!(["mcp:calc"]), "{}", enable.payload);
    stop(&env, w);
}

#[test]
fn wake_socket_status_reports_watcher_counts_and_schedules() {
    let env = Env::new("rail-status", json!({ "steps": [] }));
    env.config(CONFIG);
    script(&env);
    std::fs::write(env.home.join("scripts").join("wakes").join("broken.js"), "export function onEvent() {}").unwrap();
    let w = watch(&env);
    emit(&env, &["disk", "--summary", "noise"]);
    wait_file(&env, "watch.err", "seen noise");
    let paths = construct_core::config::Paths { home: env.home.clone() };
    let rt = tokio::runtime::Runtime::new().unwrap();
    let deadline = Instant::now() + Duration::from_millis(budget(10_000));
    loop {
        if let Some((wakes, scripts)) = rt.block_on(construct_core::wake::socket::status(&paths)) {
            let gate = scripts.iter().find(|s| s.label == "gate");
            let broken = scripts.iter().find(|s| s.label == "broken");
            let lint = wakes.iter().find(|w| w.id == "lint-watch");
            if let (Some(gate), Some(broken)) = (gate, broken)
                && gate.run_count == 1
            {
                assert!(
                    broken.error.as_deref().is_some_and(|e| e.contains("wake = { on")),
                    "the load error travels in the status snapshot: {broken:?}"
                );
                let lint = lint.expect("the timer is reported");
                assert_eq!(lint.run_count, 0);
                assert!(lint.next_fire_at.is_some(), "the interval timer knows its next fire");
                assert!(!lint.paused);
                assert!(wakes.iter().any(|w| w.id == "disk"));
                break;
            }
        }
        assert!(Instant::now() < deadline, "status never showed the script run:\n{}", file(&env, "watch.err"));
        std::thread::sleep(Duration::from_millis(50));
    }
    stop(&env, w);
}
