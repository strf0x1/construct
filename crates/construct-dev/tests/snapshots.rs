//! Golden snapshots of what the model sees and what the user sees.
//!
//! One test per shape of first request (plain turn, an indexed skill library,
//! an offered MCP server, learning review) and the
//! screens (first frame, finished turn, the `/help` panel, the status line). A refactor that changes none of these is behaviour-neutral
//! as far as the model and the user can tell; a prompt or schema edit shows up
//! as a diff.
//!
//! Never edit a `.snap` file by hand: run the tests, read the diff, and if the
//! change is intended accept it with `cargo insta accept` (or
//! `cargo xtask snapshots`) and say
//! so in the PR.

use crate::common::*;
use construct_dev::drive;
use serde_json::{Value, json};

/// The plain first request (core + everyday built-in groups) must stay under
/// this many bytes.
const PLAIN_LIMIT: usize = 10_000;

/// Replace what legitimately varies between runs and machines: temp paths,
/// session ids, the date and os lines of the system prompt.
fn normalize(env: &Env, s: &str) -> String {
    let mut s = String::from(s);
    let paths = construct_core::config::Paths { home: env.home.clone() };
    let project = construct_core::project::dir_for(&paths, &env.work);
    s = s.replace(&project.display().to_string(), &format!("{}/projects/[PROJECT]", env.home.display()));
    s = s.replace(&env.work.display().to_string(), "[WORK]");
    s = s.replace(&env.home.display().to_string(), "[HOME]");
    s = s.replace(&env.dir.display().to_string(), "[DIR]");
    s = s.replace(&format!("127.0.0.1:{}", env.port), "127.0.0.1:[PORT]");
    for (i, id) in env.sessions().iter().enumerate() {
        s = s.replace(id, &format!("[SESSION{i}]"));
        // The status line shows the id without its date.
        if let Some((_, tail)) = id.split_once('-') {
            s = s.replace(tail, &format!("[SESSION{i}]"));
        }
    }
    // `- date: YYYY-MM-DD`: keep the label, drop the ten date characters.
    let mut parts = s.split("- date: ");
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        out.push_str("- date: [DATE]");
        out.push_str(part.get(10..).unwrap_or_default());
    }
    let out = replace_env_line(&out, "- os: ", "- os: [OS]");
    replace_env_line(&out, "- hardware: ", "- hardware: [HARDWARE]")
}

/// Replace every `prefix` plus the value up to the next line boundary with
/// `replacement`, leaving the delimiter intact. The boundary is the earliest
/// of `\n`, `\n` (as in JSON-serialized requests) or `"` (a value ending at
/// a JSON string edge), so one helper serves both serialized and plain text.
fn replace_env_line(s: &str, prefix: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(idx) = rest.find(prefix) {
        out.push_str(rest.get(..idx).unwrap_or(rest));
        out.push_str(replacement);
        let value = rest.get(idx + prefix.len()..).unwrap_or("");
        let end = ["\n", "\\n", "\""].iter().filter_map(|d| value.find(d)).min().unwrap_or(value.len());
        rest = value.get(end..).unwrap_or("");
    }
    out.push_str(rest);
    out
}

/// The request wrapped with its size, so a size change is visible in review
/// even when the content diff is long.
fn shaped(env: &Env, req: &Value) -> Value {
    let req: Value = serde_json::from_str(&normalize(env, &req.to_string())).unwrap();
    json!({
        "bytes": serde_json::to_vec(&req).unwrap().len(),
        "n_tools": tool_names(&req).len(),
        "request": req,
    })
}

fn first_request(name: &str, config: &str, prompt: &str, setup: impl FnOnce(&Env)) -> (Env, Value) {
    let env = Env::new(name, json!({ "steps": [ { "text": "ok" } ] }));
    env.config(config);
    setup(&env);
    let out = env.run(&["run", "--no-learn", prompt]);
    assert!(out.status.success(), "{}", text(&out));
    let req = env.requests().into_iter().next().expect("a request");
    (env, req)
}

/// What `ls` says on Linux, written out so the snapshots are the same on any OS.
const LS_MISSING: &str = "echo \"ls: cannot access '/nonexistent-release-dir': No such file or directory\" >&2; exit 2";

#[test]
fn plain_turn() {
    let (env, req) = first_request(
        "snap-plain",
        "[tools]\ninitial = [\"web\", \"memory\", \"history\", \"jobs\"]\n",
        "explain what this function does",
        |_| {},
    );
    // Before `shaped` normalizes host-specific values: the real request
    // must carry an os line and a non-empty hardware line.
    let raw = req.to_string();
    assert!(raw.contains("- os: "), "first request has no os line: {raw}");
    let hw = raw.split("- hardware: ").nth(1).expect("first request has no hardware line");
    assert!(
        !hw.trim_start().starts_with(r#"\""#) && !hw.trim_start().starts_with('\\'),
        "hardware line is empty: {raw}"
    );
    let snap = shaped(&env, &req);
    let bytes = snap["bytes"].as_u64().unwrap() as usize;
    assert!(bytes < PLAIN_LIMIT, "plain first request is {bytes} bytes (limit {PLAIN_LIMIT})");
    insta::assert_json_snapshot!(snap);
}

/// A skill library: the system prompt indexes it and the skill tool is on
/// from the first request (ADR 0081).
#[test]
fn indexed_skill() {
    let (env, req) = first_request("snap-skill", "", "publish a new release of this crate with a changelog", |env| {
        let skill = env.home.join("skills/release-crate/SKILL.md");
        std::fs::create_dir_all(skill.parent().unwrap()).unwrap();
        std::fs::write(
                &skill,
                "---\nname: release-crate\ndescription: Publish a release of a Rust crate: bump version, changelog, tag\n---\n\n1. bump\n",
            )
            .unwrap();
    });
    insta::assert_json_snapshot!(shaped(&env, &req));
}

/// A configured MCP server is offered in `enable_tools`, not started.
#[test]
fn offered_mcp() {
    let config = format!(
        "[mcp.calc]\ncommand = \"{}\"\nargs = [\"mcp-fake\"]\ndescription = \"calculator arithmetic add numbers\"\n",
        dev_bin().display()
    );
    let (env, req) = first_request("snap-mcp", &config, "use the calc server to add 2 and 3", |_| {});
    // The dev binary's path is machine-specific and isn't sent to the model.
    insta::assert_json_snapshot!(shaped(&env, &req));
}

#[test]
fn learning_review() {
    let obs = json!({ "observations": [{
        "problem_class": "missing release output directory",
        "summary": "release dir was missing",
        "fix": "mkdir -p dist first",
        "evidence": "ls: cannot access '/nonexistent-release-dir'"
    }] })
    .to_string();
    let env = Env::new(
        "snap-learn",
        json!({ "steps": [
            { "call": "shell", "args": { "command": LS_MISSING } },
            { "call": "shell", "args": { "command": "exit 2" } },
            { "call": "shell", "args": { "command": "false" } },
            { "text": "released" },
            { "text": "Nothing to save." }
        ], "side": [obs] }),
    );
    // The review is the `skills` strategy's; the default's reflection is `hybrid_reflection`.
    env.config("[learn]\nstrategy = \"skills\"\n");
    let out = env.run(&["run", "--no-learn", "release the crate. I always do this on Fridays."]);
    assert!(out.status.success(), "{}", text(&out));
    let out = env.run(&["learn", "--session", &env.sessions()[0]]);
    assert!(out.status.success(), "{}", text(&out));
    let review = env
        .requests()
        .into_iter()
        .find(|r| r["messages"][0]["content"].as_str().unwrap_or("").contains("learning pass"))
        .expect("review request");
    insta::assert_json_snapshot!(shaped(&env, &review));
}

#[test]
fn hybrid_reflection() {
    let env = Env::new(
        "snap-hybrid",
        json!({ "steps": [
            { "call": "shell", "args": { "command": LS_MISSING } },
            { "text": "released" }
        ], "side": ["{}"] }),
    );
    let out = env.run(&["run", "--no-learn", "release the crate. I always do this on Fridays."]);
    assert!(out.status.success(), "{}", text(&out));
    let out = env.run(&["learn", "--session", &env.sessions()[0]]);
    assert!(out.status.success(), "{}", text(&out));
    let reflection = env
        .requests()
        .into_iter()
        .find(|r| r["messages"][0]["content"].as_str().unwrap_or("").contains("Each lesson has a shape"))
        .expect("the default strategy's reflection");
    insta::assert_json_snapshot!(shaped(&env, &reflection));
}

/// Screen text with trailing spaces trimmed, durations, token counters and
/// cache rates masked, and the env's paths normalised.
fn screen(env: &Env, d: &drive::Driver) -> String {
    let lines: Vec<String> = d.text().lines().map(masked).collect();
    normalize(env, &lines.join("\n"))
}

/// Token counts, cache rates and the context gauge come from request bytes,
/// so they move with the length of this machine's temp paths (the gauge sits
/// near 1%, where a few bytes flip `<1%` and `~1%`); the status-line test
/// proves them.
fn masked(line: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let (mut billed, mut cache, mut ctx) = (false, false, false);
    for w in line.trim_end().split(' ') {
        // After `ctx`: its bar (when wide enough to draw one) is dropped and
        // its percentage becomes `[CTX]`.
        if ctx && w.chars().any(|c| matches!(c, '▰' | '▱')) {
            continue;
        }
        let token = if ctx && w.ends_with('%') {
            ctx = false;
            "[CTX]"
        } else if is_duration(w) {
            "[T]"
        } else if billed && (w.starts_with('↑') || w.starts_with('↓')) {
            "[TOKENS]"
        } else if cache && w.ends_with('%') {
            cache = false;
            "[CACHE]"
        } else {
            if w != "billed" {
                billed = false;
            }
            cache = w == "cache";
            ctx = false;
            w
        };
        if w == "billed" {
            billed = true;
        }
        if w == "ctx" {
            ctx = true;
        }
        out.push(token.to_string());
    }
    out.join(" ")
}

/// `4ms`, `0.0s`, `12s`: timings that vary run to run.
fn is_duration(w: &str) -> bool {
    let num = w.strip_suffix("ms").or_else(|| w.strip_suffix('s')).unwrap_or("");
    !num.is_empty()
        && num.chars().all(|c| c.is_ascii_digit() || c == '.')
        && num.starts_with(|c: char| c.is_ascii_digit())
}

#[test]
fn screens() {
    let env = Env::new(
        "snap-tui",
        json!({ "steps": [
            { "call": "shell", "args": { "command": "echo from-the-shell" } },
            { "text": "## Done\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\nAll **good**." }
        ] }),
    );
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
    let run = |d: &mut drive::Driver, log: &mut Vec<u8>, script: &str| {
        if let Err(e) = drive::run_script(d, script, log) {
            panic!("{e:#}\n{}", String::from_utf8_lossy(log));
        }
    };
    run(&mut d, &mut log, &format!("wait \"ask construct\" {short}\nsettle 300 {long}\n"));
    insta::assert_snapshot!("first_frame", screen(&env, &d));
    run(
        &mut d,
        &mut log,
        &format!("type run it\nkey enter\nwait \"All good.\" {long}\nwait \"2 steps\" {long}\nsettle 300 {long}\n"),
    );
    insta::assert_snapshot!("finished_turn", screen(&env, &d));
    d.kill();
}

/// `/help` with one skill in the library: the commands, skills and keys
/// boxes, one row per entry.
#[test]
fn help_panel() {
    let env = Env::new("snap-help", json!({ "steps": [ { "text": "unused" } ] }));
    let skill = env.home.join("skills/release-crate/SKILL.md");
    std::fs::create_dir_all(skill.parent().unwrap()).unwrap();
    std::fs::write(
        &skill,
        "---\nname: release-crate\ndescription: Publish a release of a Rust crate\n---\n\n1. bump\n",
    )
    .unwrap();
    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        100,
        44,
    )
    .unwrap();
    let mut log = Vec::new();
    let (short, long) = (budget(3000), budget(5000));
    let script =
        format!("wait \"ask construct\" {short}\ntype /help\nkey enter\nwait \"╭─ keys\" {short}\nsettle 300 {long}\n");
    if let Err(e) = drive::run_script(&mut d, &script, &mut log) {
        panic!("{e:#}\n{}", String::from_utf8_lossy(&log));
    }
    insta::assert_snapshot!("help_panel", screen(&env, &d));
    d.kill();
}

/// At 80 columns with a toast showing, the counters and the session id stay
/// on the status line; the toast gives way to them, not the other way round.
#[test]
fn status_line_keeps_counters_beside_a_toast() {
    let env = Env::new("snap-status", json!({ "steps": [ { "text": "done" } ] }));
    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        80,
        24,
    )
    .unwrap();
    let mut log = Vec::new();
    let (short, long) = (budget(3000), budget(5000));
    // The activity line carries "esc to interrupt" until `TurnEnd`; a ctrl-c
    // pressed after the reply is drawn but before that event interrupts the
    // finished turn instead of arming quit, so wait for the turn to end first.
    let script = format!(
        "wait \"ask construct\" {short}\ntype hi\nkey enter\nwait \"done\" {long}\ngone \"esc to interrupt\" {short}\nkey ctrl-c\nwait \"press ctrl+c\" {short}\n"
    );
    if let Err(e) = drive::run_script(&mut d, &script, &mut log) {
        panic!("{e:#}\n{}", String::from_utf8_lossy(&log));
    }
    let last = screen(&env, &d).lines().rfind(|l| !l.is_empty()).unwrap().to_string();
    // The prompt's size shifts a token or two with the path lengths of the machine.
    let masked = last
        .split(' ')
        .map(|w| {
            // Counts read `998` or `↑998`; the arrow stays.
            let (arrow, n) = w.strip_prefix(['↑', '↓']).map_or(("", w), |n| (w.strip_suffix(n).unwrap_or(""), n));
            if n.chars().next().is_some_and(|c| c.is_ascii_digit()) && n.len() < 6 && !n.contains('%') {
                format!("{arrow}[N]")
            } else {
                w.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    insta::assert_snapshot!("status_line_with_toast", masked);
    // At 80 columns the counters are compact: no meter, no `billed` label.
    assert!(last.contains(" · ↑") && last.contains("cache"), "{last}");
    d.kill();
}
