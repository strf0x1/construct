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
