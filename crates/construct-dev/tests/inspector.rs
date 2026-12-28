//! End-to-end TUI tests for Wave Capsules (grouping contiguous routine tool
//! calls around edits and failures) and the Tool Inspector overlay (`Ctrl+O`).

use crate::common::*;
use construct_dev::drive;
use serde_json::json;

fn play(d: &mut drive::Driver, script: &str) {
    let mut log = Vec::new();
    if let Err(e) = drive::run_script(d, script, &mut log) {
        panic!("{e:#}\n{}", String::from_utf8_lossy(&log));
    }
}

fn tui(env: &Env, cols: u16, rows: u16) -> drive::Driver {
    drive::Driver::spawn(&[construct().display().to_string()], &env.env(), Some(env.work.to_str().unwrap()), cols, rows)
        .unwrap()
}

#[test]
fn wave_capsules_fold_routine_tools_and_inspector_drills_and_pins() {
    let env = Env::new(
        "inspector-e2e",
        json!({ "steps": [
            { "calls": [
                { "call": "read", "args": { "path": "alpha.txt" } },
                { "call": "read", "args": { "path": "beta.txt" } },
                { "call": "grep", "args": { "pattern": "needle" } }
            ] },
            { "call": "edit", "args": { "path": "alpha.txt", "old_string": "needle", "new_string": "patched" } },
            { "call": "bash", "args": { "command": "echo failing-check >&2; exit 2" } },
            { "text": "Investigation complete." }
        ] }),
    );
    env.config("[learn]\nenabled = false\n");
    std::fs::write(env.work.join("alpha.txt"), "line1\nneedle\nline3\n").unwrap();
    std::fs::write(env.work.join("beta.txt"), "beta-secret-contents\n").unwrap();

    let mut d = tui(&env, 110, 34);
    play(
        &mut d,
        "wait \"ask construct\" 5000\n\
         type inspect this repo\n\
         key enter\n\
         wait \"Investigation complete.\" 8000\n\
         gone \"esc to interrupt\" 3000\n\
         settle 250 3000\n\
         expect \"2 read · 1 grep\"\n\
         expect \"edit\"\n\
         expect \"failing-check\"\n",
    );

    // The folded routine read contents are NOT exploded onto the main transcript.
    let before = d.text();
    assert!(!before.contains("beta-secret-contents"), "folded read leaked into transcript:\n{before}");

    // Open the Tool Inspector with Ctrl+O, filter with vim `/`, inspect beta.txt,
    // toggle raw args with `i`, and pin just that one read inline with Enter.
    play(
        &mut d,
        "key ctrl-o\n\
         wait \"inspector\" 3000\n\
         type /beta\n\
         key enter\n\
         wait \"beta-secret-contents\" 3000\n\
         type i\n\
         wait \"· args\" 3000\n\
         expect \"path\"\n\
         type i\n\
         wait \"beta-secret-contents\" 3000\n\
         key enter\n\
         gone \"inspector\" 3000\n\
         wait \"beta-secret-contents\" 3000\n\
         expect \"◈\"\n",
    );

    // Reopen inspector, toggle errors-only (`e`), verify failing bash shows, close with Esc.
    play(
        &mut d,
        "key ctrl-o\n\
         wait \"inspector\" 3000\n\
         type e\n\
         wait \"· errors\" 3000\n\
         wait \"failing-check\" 3000\n\
         key esc\n\
         gone \"inspector\" 3000\n",
    );

    d.kill();
}

#[test]
fn multi_step_reasoning_and_tools_still_roll_up_into_one_capsule() {
    let env = Env::new(
        "inspector-reasoning",
        json!({ "steps": [
            { "reasoning": "First let me read alpha.", "call": "read", "args": { "path": "alpha.txt" } },
            { "reasoning": "Next let me read beta.", "call": "read", "args": { "path": "beta.txt" } },
            { "reasoning": "Now check with bash.", "call": "bash", "args": { "command": "echo check-ok" } },
            { "reasoning": "All clear.", "text": "Everything looks healthy." }
        ] }),
    );
    env.config("[learn]\nenabled = false\n");
    std::fs::write(env.work.join("alpha.txt"), "a\n").unwrap();
    std::fs::write(env.work.join("beta.txt"), "b\n").unwrap();

    let mut d = tui(&env, 110, 30);
    play(
        &mut d,
        "wait \"ask construct\" 5000\n\
         type check alpha and beta\n\
         key enter\n\
         wait \"Everything looks healthy.\" 8000\n\
         gone \"esc to interrupt\" 3000\n\
         settle 250 3000\n\
         expect \"2 read · 1 bash\"\n\
         expect \"thoughts\"\n",
    );
    let screen = d.text();
    assert!(!screen.contains("check-ok"), "rolled-up bash output should stay folded:\n{screen}");

    // Ctrl+O then `r` reveals the absorbed reasoning blocks inside the inspector.
    play(
        &mut d,
        "key ctrl-o\n\
         wait \"inspector\" 3000\n\
         type r\n\
         wait \"· +thought\" 3000\n\
         key esc\n\
         gone \"inspector\" 3000\n",
    );
    d.kill();
}

#[test]
fn edits_fold_and_reopen_with_numbered_context_without_growing_the_model_result() {
    let env = Env::new(
        "edit-view",
        json!({"steps":[
            {"call":"edit","args":{"path":"demo.rs","edits":[
                {"old_text":"row-05","new_text":"first\ninserted"},
                {"old_text":"row-16","new_text":"last"}
            ]}},
            {"call":"edit","args":{"path":"other.toml","old_string":"false","new_string":"true"}},
            {"text":"Changed `enabled`."}
        ]}),
    );
    let file: String = (1..=20).map(|i| format!("row-{i:02}\n")).collect();
    let secret = format!("sk-{}", "a".repeat(24));
    std::fs::write(env.work.join("demo.rs"), file.replace("row-03", &secret)).unwrap();
    std::fs::write(env.work.join("other.toml"), "enabled = false\n").unwrap();
    let mut vars = env.env();
    vars.extend([
        ("COLORFGBG".into(), "15;0".into()),
        ("CONSTRUCT_CODE_BG".into(), "on".into()),
        ("CONSTRUCT_EDIT_MOUSE".into(), "on".into()),
    ]);
    let mut d =
        drive::Driver::spawn(&[construct().display().to_string()], &vars, Some(env.work.to_str().unwrap()), 90, 42)
            .unwrap();
    play(
        &mut d,
        r#"
wait "ask construct" 5000
type make two edits
key enter
wait "2 edits" 8000
expect "+4 −3"
expect-style enabled fg=#bb9af7 bg=#24283b
"#,
    );
    assert!(!d.text().contains("inserted"));
    // The display must come from the recorded edit even when the file has changed.
    std::fs::write(env.work.join("demo.rs"), "replaced\n").unwrap();
    play(
        &mut d,
        r#"
click demo.rs
wait "inserted" 3000
expect "2   row-02"
expect "5 - row-05"
expect "6 + inserted"
expect "16 - row-16"
expect "17 + last"
expect "20   row-19"
expect-style "row-16" bg=#37232f
expect-style "inserted" bg=#20312c
"#,
    );
    let screen = d.text();
    for absent in ["row-01", "row-10", "row-20", "enabled = true", "replaced"] {
        assert!(!screen.contains(absent), "{absent} leaked into the patch:\n{screen}");
    }
    play(
        &mut d,
        r#"
click "2 edits"
wait "enabled = true" 3000
expect "inserted"
click "2 edits"
gone "inserted" 3000
gone "enabled = true" 3000
key alt-o
wait "inserted" 3000
key alt-o
gone "inserted" 3000
key ctrl-o
wait "inspector" 3000
expect "1 + enabled = true"
"#,
    );
    let end = env.journal().into_iter().find(|r| r.ty == "tool_end").unwrap().payload;
    assert!(!end.to_string().contains(&secret));
    assert!(end["data"]["diff_preview"].as_str().unwrap().contains("[REDACTED"));
    let model = last_tool_result(&env.requests()[1]);
    assert!(model.contains("+inserted") && !model.contains("@@") && !model.contains("row-02"), "{model}");
    d.kill();
}

#[test]
fn edits_on_light_terminals_keep_native_colors_and_mouse_opt_out() {
    let env = Env::new(
        "light-edits",
        json!({"steps":[
            {"call":"edit","args":{"path":"a.rs","old_string":"false","new_string":"true"}},
            {"text":"Changed `flag`."}
        ]}),
    );
    std::fs::write(env.work.join("a.rs"), "let flag = false;\n").unwrap();
    let mut vars = env.env();
    vars.extend([("COLORFGBG".into(), "0;15".into()), ("CONSTRUCT_EDIT_MOUSE".into(), "off".into())]);
    let mut d =
        drive::Driver::spawn(&[construct().display().to_string()], &vars, Some(env.work.to_str().unwrap()), 58, 20)
            .unwrap();
    play(
        &mut d,
        r#"
wait "ask construct" 5000
type go
key enter
wait "1 edit" 8000
expect-style flag bg=default underline
key alt-o
wait "1 + let" 3000
expect-style true fg=default bg=default
"#,
    );
    assert!(!d.raw.windows(8).any(|w| w == b"\x1b[?1000h"));
    d.kill();
}

#[test]
fn diff_popout_shows_colorized_session_edits_and_jumps_files() {
    let env = Env::new(
        "diff-popout-e2e",
        json!({ "steps": [
            { "call": "edit", "args": { "path": "alpha.rs", "old_string": "let value = 1;", "new_string": "let value = 2;" } },
            { "call": "edit", "args": { "path": "beta.toml", "old_string": "mode = \"old\"", "new_string": "mode = \"new\"" } },
            { "text": "both updated" }
        ] }),
    );
    env.config("[learn]\nenabled = false\n");
    std::fs::write(env.work.join("alpha.rs"), "fn main() {\n    let value = 1;\n}\n").unwrap();
    std::fs::write(env.work.join("beta.toml"), "mode = \"old\"\n").unwrap();
    let mut d = tui(&env, 120, 36);
    // Before any edits: no model request, just the notice.
    play(
        &mut d,
        "wait \"ask construct\" 5000\ntype /diff\nkey enter\nwait \"no file edits in this session yet\" 2000\n",
    );
    assert_eq!(env.requests().len(), 0, "empty /diff must not call the model");
    play(&mut d, "type update both files\nkey enter\nwait \"both updated\" 8000\ngone \"esc to interrupt\" 3000\n");
    play(
        &mut d,
        "type /diff\nkey enter\nwait \"diff · 2 files\" 3000\nexpect \"alpha.rs\"\nexpect \"beta.toml\"\nexpect \"let value = 2\"\n",
    );
    play(&mut d, "key tab\nsettle 100 2000\nkey esc\ngone \"diff · 2 files\" 2000\n");
    // Reopen via Alt+D, then toggle it closed with Alt+D again.
    play(&mut d, "key alt-d\nwait \"diff · 2 files\" 3000\nkey alt-d\ngone \"diff · 2 files\" 2000\n");
    d.kill();
}
