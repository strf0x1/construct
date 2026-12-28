//! The slash palette and `/<skill>` from the user's side: what the palette
//! lists as they type, what Enter leaves in the input, and what the model is
//! sent when a skill is run by name.

use crate::common::*;
use construct_dev::drive;
use serde_json::{Value, json};

const SKILL_MD: &str = "---\nname: create-verification\ndescription: Build a verification skill that drives the app\n---\n\n1. Find-the-entry-point.\n";

/// The text of the last user message in a request.
fn last_user(req: &Value) -> String {
    req["messages"]
        .as_array()
        .and_then(|m| m.iter().rfind(|m| m["role"] == "user"))
        .and_then(|m| m["content"].as_str())
        .unwrap_or_default()
        .to_string()
}

fn run(d: &mut drive::Driver, log: &mut Vec<u8>, script: &str) {
    if let Err(e) = drive::run_script(d, script, log) {
        panic!("{e:#}\n{}", String::from_utf8_lossy(log));
    }
}

/// A skill the agent writes in turn 1 is in the palette and runnable in
/// turn 2, with no restart: `/cre` lists it first, Enter completes it, and
/// the request carries its SKILL.md and what the user typed after it.
#[test]
fn a_skill_written_mid_session_runs_from_the_palette() {
    let env = Env::new(
        "slash-skill",
        json!({ "steps": [
            { "call": "skill_manage", "args": { "action": "create", "name": "create-verification", "content": SKILL_MD } },
            { "text": "made-it" },
            { "text": "ran-it" },
            { "text": "ran-again" }
        ] }),
    );
    env.config("[learn]\nenabled = false\n");
    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        100,
        30,
    )
    .unwrap();
    let mut log = Vec::new();
    let (short, long) = (budget(3000), budget(5000));
    run(
        &mut d,
        &mut log,
        &format!(
            "wait \"ask construct\" {short}\ntype make a skill for verification\nkey enter\nwait \"made-it\" {long}\n\
             type /cre\nwait \"▸ /create-verification\" {short}\n"
        ),
    );
    let screen = d.text();
    let rows: Vec<&str> = screen.lines().skip_while(|l| !l.starts_with("› /cre")).skip(1).collect();
    assert!(rows[0].contains("▸ /create-verification") && rows[0].contains("Build a verification"), "{screen}");

    run(&mut d, &mut log, &format!("key enter\ngone \"▸ /create-verification\" {short}\n"));
    let screen = d.text();
    assert!(screen.lines().any(|l| l.trim_end() == "› /create-verification"), "enter completes it\n{screen}");

    run(&mut d, &mut log, &format!("type do-the-thing\nkey enter\nwait \"ran-it\" {long}\n"));
    let reqs = env.requests();
    let sent = last_user(reqs.last().unwrap());
    assert!(sent.contains("<skill name=\"create-verification\""), "{sent}");
    assert!(sent.contains("1. Find-the-entry-point."), "the SKILL.md body: {sent}");
    assert!(sent.trim_end().ends_with("do-the-thing"), "the request comes last: {sent}");
    let invoked: Vec<_> = env.journal().into_iter().filter(|r| r.ty == "invoke").collect();
    assert_eq!(invoked.len(), 1);
    assert_eq!(invoked[0].payload["skill"], "create-verification");
    assert_eq!(invoked[0].payload["scope"], "global");

    // `/skills <name> <request>` runs it too.
    run(
        &mut d,
        &mut log,
        &format!("type /skills create-verification again-please\nkey enter\nwait \"ran-again\" {long}\n"),
    );
    let sent = last_user(env.requests().last().unwrap());
    assert!(sent.contains("1. Find-the-entry-point.") && sent.ends_with("again-please"), "{sent}");
    d.kill();
}

/// Built-in commands run from the palette, esc closes it, and a name that is
/// neither a command nor a skill is still an unknown command.
#[test]
fn the_palette_runs_commands_and_esc_closes_it() {
    let env = Env::new("slash-builtin", json!({ "steps": [ { "text": "unused" } ] }));
    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        100,
        30,
    )
    .unwrap();
    let mut log = Vec::new();
    let short = budget(3000);
    run(
        &mut d,
        &mut log,
        &format!(
            "wait \"ask construct\" {short}\ntype /mem\nwait \"▸ /memory\" {short}\nkey enter\nwait \"memory is empty\" {short}\n\
             type /model\nwait \"▸ /model\" {short}\nkey enter\nwait \"no models in the catalog yet\" {short}\n"
        ),
    );
    assert!(
        d.text().lines().all(|l| l.trim_end() != "› /model"),
        "an optional argument runs, not completes\n{}",
        d.text()
    );
    run(
        &mut d,
        &mut log,
        &format!(
            "key ctrl-u\ntype /he\nwait \"▸ /help\" {short}\nkey esc\ngone \"▸ /help\" {short}\n\
             key ctrl-u\ntype /zzz-nope extra\nkey enter\nwait \"unknown command /zzz-nope\" {short}\n"
        ),
    );
    assert!(env.requests().is_empty(), "no slash command reached the model");
    d.kill();
}

/// After `/model ` the palette lists the endpoint's cached models with their
/// window and price; enter completes the id, a second enter switches to it,
/// and an id the list does not know still works, with no list shown for it.
#[test]
fn model_ids_complete_from_the_cached_list() {
    let env = Env::new("slash-model-ids", json!({ "steps": [ { "text": "unused" } ] }));
    env.config("model = \"mock\"\n[provider]\ndialect = \"openrouter\"\n[learn]\nenabled = false\n");
    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        100,
        30,
    )
    .unwrap();
    let mut log = Vec::new();
    let short = budget(3000);
    // The list is fetched at startup; typed before it lands, the palette catches up.
    run(
        &mut d,
        &mut log,
        &format!(
            "wait \"ask construct\" {short}\ntype /model mock/\nwait \"▸ mock/small\" {short}\n\
             expect \"32.8k\"\nkey enter\ngone \"32.8k\" {short}\n"
        ),
    );
    assert!(d.text().lines().any(|l| l.trim_end() == "› /model mock/small"), "enter completes the id\n{}", d.text());
    run(&mut d, &mut log, &format!("key enter\nwait \"model → mock/small\" {short}\nexpect \"32.8k ctx\"\n"));
    run(
        &mut d,
        &mut log,
        &format!(
            "type /model not-in-the-list\ngone \"▸\" {short}\nkey enter\nwait \"model → not-in-the-list\" {short}\n"
        ),
    );
    assert!(env.requests().is_empty(), "no model request was made");
    d.kill();
}

/// `/effort` shows the level, rejects a name it does not know, and sets the
/// main loop's `reasoning_effort` from the next request on. The journal's
/// `model` row carries it, so a resumed session asks for the same.
#[test]
fn effort_sets_the_turns_reasoning_and_resume_keeps_it() {
    let env = Env::new("slash-effort", json!({ "steps": [ { "text": "first reply" }, { "text": "second reply" } ] }));
    env.config("model = \"mock\"\n[learn]\nenabled = false\n");
    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        100,
        30,
    )
    .unwrap();
    let mut log = Vec::new();
    let short = budget(3000);
    run(
        &mut d,
        &mut log,
        &format!(
            "wait \"ask construct\" {short}\ntype /effort\nwait \"▸ /effort\" {short}\nkey enter\n\
             wait \"reasoning effort: default (the provider's setting)\" {short}\n\
             type /effort hard\ngone \"▸\" {short}\nkey enter\nwait \"not a level: hard\" {short}\n\
             type /effort high\ngone \"▸\" {short}\nkey enter\nwait \"reasoning effort → high\" {short}\n\
             type /effort high\ngone \"▸\" {short}\nkey enter\nwait \"reasoning effort is already high\" {short}\n\
             type hello\nkey enter\nwait \"first reply\" {short}\n"
        ),
    );
    d.kill();
    let sent = env.requests();
    assert_eq!(sent.len(), 1, "a setting makes no request");
    assert_eq!(sent[0]["reasoning_effort"], "high", "{}", sent[0]);

    let id = env.sessions().pop().expect("the session");
    assert!(env.run(&["--resume", &id, "run", "again"]).status.success());
    let sent = env.requests();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1]["reasoning_effort"], "high", "resume keeps the level: {}", sent[1]);
    let row = env.journal().into_iter().rfind(|r| r.ty == "model").expect("a model row");
    assert_eq!(row.payload["effort"], "high");
}

/// The listing commands draw rounded boxes like `/help`: `/models` rows with
/// the window and price, `/memory` one box per store with its use of the cap,
/// `/skills` the library, `/status` the session. All of them stay off the model.
#[test]
fn listing_commands_draw_boxes() {
    let env = Env::new("slash-boxes", json!({ "steps": [ { "text": "unused" } ] }));
    env.config("model = \"mock\"\n[provider]\ndialect = \"openrouter\"\n[learn]\nenabled = false\n");
    let skill = env.home.join("skills/release-crate/SKILL.md");
    std::fs::create_dir_all(skill.parent().unwrap()).unwrap();
    std::fs::write(
        &skill,
        "---\nname: release-crate\ndescription: Publish a release of a Rust crate\n---\n\n1. bump\n",
    )
    .unwrap();
    let mem = env.home.join("memory");
    std::fs::create_dir_all(&mem).unwrap();
    std::fs::write(mem.join("MEMORY.md"), "the box runs arch linux\n§\nprefers rustfmt defaults").unwrap();
    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        110,
        50,
    )
    .unwrap();
    let mut log = Vec::new();
    let (short, long) = (budget(3000), budget(8000));
    run(
        &mut d,
        &mut log,
        &format!(
            "wait \"ask construct\" {short}\nwait \"cache 0% · \" {long}\ntype /models small\nkey enter\nwait \"mock/small\" {short}\n\
             expect \"╭─ models\"\nexpect \"$0.30/$2.50\"\ntype /memory\nkey enter\nwait \"prefers rustfmt defaults\" {short}\n"
        ),
    );
    let screen = d.text();
    assert!(screen.contains("╭─ Your notes on this machine and its tools · "), "{screen}");
    assert!(screen.contains("│ •  the box runs arch linux"), "{screen}");
    run(&mut d, &mut log, &format!("type /skills\nkey enter\nwait \"╭─ skills\" {short}\nexpect \"release-crate\"\n"));
    assert!(d.text().contains("run one with /<name> <request>"), "{}", d.text());
    run(&mut d, &mut log, &format!("type /status\nkey enter\nwait \"╭─ status\" {short}\nexpect \"requests  0\"\n"));
    assert!(env.requests().is_empty(), "no slash command reached the model");
    d.kill();
}

/// `/skill-creator` injects the built-in guide, dynamically enables the
/// skill-write group even under `[tools] initial = []`, journals a
/// built-in invoke, and bare `/skill-creator` uses the default prompt.
#[test]
fn skill_creator_command_guides_and_creates_skill() {
    const RELEASE_MD: &str = "---\nname: crate-release\ndescription: Release a crate: build, tag, publish\n---\n\n1. cargo build --release\n2. cargo publish\n";
    let env = Env::new(
        "slash-skill-creator",
        json!({ "steps": [
            { "call": "skill_manage", "args": { "action": "create", "scope": "project", "name": "crate-release", "content": RELEASE_MD } },
            { "text": "created crate-release" },
            { "text": "tell me about the workflow" }
        ] }),
    );
    env.config("[tools]\ninitial = []\n[learn]\nenabled = false\n");
    std::fs::create_dir_all(env.work.join(".git")).unwrap();
    std::fs::write(env.work.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        100,
        30,
    )
    .unwrap();
    let mut log = Vec::new();
    let (short, long) = (budget(3000), budget(5000));
    run(
        &mut d,
        &mut log,
        &format!(
            "wait \"ask construct\" {short}\ntype /skill-creator release checklist for crates\nkey enter\nwait \"created crate-release\" {long}\n"
        ),
    );
    let reqs = env.requests();
    let first = reqs.first().expect("first request");
    let sent = last_user(first);
    assert!(sent.contains("<skill name=\"skill-creator\""), "{sent}");
    assert!(sent.contains("skill_manage"), "construct-native guidance: {sent}");
    assert!(sent.contains("release checklist for crates"), "{sent}");
    let tools: Vec<String> = first["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["function"]["name"].as_str().map(String::from))
        .collect();
    assert!(tools.contains(&"skill_manage".to_string()), "skill-write enabled: {tools:?}");
    assert!(tools.contains(&"skill".to_string()), "skill tool enabled: {tools:?}");
    let invoked: Vec<_> = env.journal().into_iter().filter(|r| r.ty == "invoke").collect();
    assert_eq!(invoked.len(), 1);
    assert_eq!(invoked[0].payload["skill"], "skill-creator");
    assert_eq!(invoked[0].payload["scope"], "built-in");
    let written = std::fs::read_dir(env.home.join("projects"))
        .unwrap()
        .flatten()
        .map(|e| e.path().join("skills/crate-release/SKILL.md"))
        .find(|p| p.exists())
        .expect("project skill written on disk");
    assert!(std::fs::read_to_string(written).unwrap().contains("cargo publish"));
    run(&mut d, &mut log, &format!("type /skill-creator\nkey enter\nwait \"tell me about the workflow\" {long}\n"));
    let sent = last_user(env.requests().last().unwrap());
    assert!(sent.contains("<skill name=\"skill-creator\""), "{sent}");
    assert!(sent.contains("Help me create a construct skill."), "default prompt: {sent}");
    d.kill();
}
