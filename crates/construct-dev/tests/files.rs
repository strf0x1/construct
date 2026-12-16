//! Session files overlay: `/files` picker, markdown/code viewer, external
//! editor handoff, bounds/binary handling, and rebuild from the journal.

use crate::common::*;
use construct_dev::drive;
use serde_json::{Value, json};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

fn play(d: &mut drive::Driver, script: &str) {
    let mut log = Vec::new();
    if let Err(e) = drive::run_script(d, script, &mut log) {
        panic!("{e:#}\n{}", String::from_utf8_lossy(&log));
    }
}

fn editor(env: &Env) -> (PathBuf, PathBuf) {
    let script = env.dir.join("fake-editor.sh");
    let called = env.dir.join("editor-called");
    let body = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$1\" > '{}'\nprintf '\\n// edited by external editor\\n' >> \"$1\"\n",
        called.display()
    );
    std::fs::write(&script, body).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    (script, called)
}

fn tui(env: &Env, args: &[&str], editor: &Path) -> drive::Driver {
    let mut command = vec![construct().display().to_string()];
    command.extend(args.iter().map(|s| s.to_string()));
    let mut vars = env.env();
    vars.extend([
        ("EDITOR".into(), editor.display().to_string()),
        ("VISUAL".into(), String::new()),
        ("COLORFGBG".into(), "15;0".into()),
        ("CONSTRUCT_CODE_BG".into(), "on".into()),
    ]);
    drive::Driver::spawn(&command, &vars, Some(env.work.to_str().unwrap()), 100, 32).unwrap()
}

fn file_steps(notes: &str, lib: &str) -> Value {
    json!({ "steps": [
        { "call": "write", "args": { "path": "notes.md", "content": notes } },
        { "call": "write", "args": { "path": "lib.rs", "content": lib } },
        { "text": "Done." }
    ]})
}

const NOTES: &str = "# Session notes\n\nA quick summary of the work.\n\n- first item\n- second item\n\n| Name | Value |\n| --- | --- |\n| alpha | 1 |\n| beta | 2 |\n\n```rust\npub fn hello() -> &'static str {\n    \"hello\"\n}\n```\n";
const LIB: &str = "use std::fmt;\n\npub fn add(a: i32, b: i32) -> i32 {\n    // add two numbers\n    a + b\n}\n";

#[test]
fn files_picker_views_markdown_code_and_external_editor_refreshes() {
    let env = Env::new("files-e2e", file_steps(NOTES, LIB));
    env.config("[learn]\nenabled = false\n");
    let (script, called) = editor(&env);
    let mut d = tui(&env, &[], &script);
    play(
        &mut d,
        "wait \"ask construct\" 5000\n\
         type write the session notes and helper\n\
         key enter\n\
         wait \"Done.\" 8000\n\
         gone \"esc to interrupt\" 3000\n\
         settle 250 3000\n\
         type /files\n\
         key enter\n\
         wait \"filter files by path\" 3000\n\
         expect \"lib.rs\"\n\
         expect \"notes.md\"\n\
         expect \"created\"\n\
         type notes\n\
         wait \"1/2\" 3000\n\
         key enter\n\
         wait \"Session notes\" 3000\n\
         expect \"A quick summary of the work.\"\n\
         expect \"first item\"\n\
         expect \"alpha\"\n\
         expect \"pub fn hello\"\n\
         gone \"# Session notes\" 1000\n\
         expect-style \"Session notes\" fg=#bb9af7 bold\n\
         expect-style \"pub\" fg=#bb9af7\n\
         key esc\n\
         wait \"notes.md\" 3000\n\
         key ctrl-u\n\
         type lib\n\
         wait \"1/2\" 3000\n\
         key enter\n\
         wait \"pub fn add\" 3000\n\
         expect \"1 │ use std::fmt;\"\n\
         expect-style \"pub\" fg=#bb9af7 bg=#24283b\n\
         expect-style \"// add two numbers\" fg=#969ec0\n\
         key ctrl-e\n\
         wait \"edited by external editor\" 5000\n\
         expect \"pub fn add\"\n\
         key esc\n\
         wait \"lib.rs\" 3000\n\
         key ctrl-u\n\
         type notes\n\
         wait \"1/2\" 3000\n\
         key ctrl-e\n\
         sleep 300\n\
         key enter\n\
         wait \"edited by external editor\" 5000\n\
         key esc\n\
         wait \"notes.md\" 3000\n\
         key esc\n\
         gone \"files session\" 3000\n",
    );
    d.kill();
    let lib = std::fs::read_to_string(env.work.join("lib.rs")).unwrap();
    let notes = std::fs::read_to_string(env.work.join("notes.md")).unwrap();
    assert!(lib.contains("// edited by external editor"), "{lib}");
    assert!(notes.contains("// edited by external editor"), "{notes}");
    let called = std::fs::read_to_string(&called).unwrap();
    assert!(called.trim().ends_with("notes.md"), "{called}");
    let writes = env.journal().into_iter().filter(|r| r.ty == "tool_end" && r.payload["name"] == "write").count();
    assert_eq!(writes, 2, "both writes recorded in the journal");
    let raw = &d.raw;
    assert!(raw.windows(8).any(|w| w == b"\x1b[?1049l"), "TUI left the alternate screen for the editor");
    assert!(raw.windows(8).filter(|w| *w == b"\x1b[?1049h").count() >= 2, "TUI restored the alternate screen");
}

#[test]
fn files_viewer_bounds_large_files_and_refuses_binary() {
    let big = format!("{}\n", "0123456789abcdef".repeat(300 * 1024 / 16));
    let binary = "ab\u{0}cd".to_string();
    let env = Env::new(
        "files-bounds",
        json!({ "steps": [
            { "call": "write", "args": { "path": "big.txt", "content": big } },
            { "call": "write", "args": { "path": "binary.dat", "content": binary } },
            { "text": "Done." }
        ]}),
    );
    env.config("[learn]\nenabled = false\n");
    let (script, _) = editor(&env);
    let mut d = tui(&env, &[], &script);
    play(
        &mut d,
        "wait \"ask construct\" 5000\n\
         type write large and binary files\n\
         key enter\n\
         wait \"Done.\" 8000\n\
         gone \"esc to interrupt\" 3000\n\
         settle 250 3000\n\
         type /files\n\
         key enter\n\
         wait \"filter files by path\" 3000\n\
         type big\n\
         wait \"1/2\" 3000\n\
         key enter\n\
         wait \"truncated\" 3000\n\
         expect \"256.0 KiB\"\n\
         expect \"300.0 KiB\"\n\
         expect \"1 │ 0123456789abcdef\"\n\
         key esc\n\
         wait \"big.txt\" 3000\n\
         key ctrl-u\n\
         type binary\n\
         wait \"1/2\" 3000\n\
         key enter\n\
         wait \"binary file\" 3000\n\
         expect \"not shown\"\n\
         key esc\n\
         wait \"binary.dat\" 3000\n\
         key esc\n\
         gone \"files session\" 3000\n",
    );
    d.kill();
    let ends = env.journal().into_iter().filter(|r| r.ty == "tool_end" && r.payload["name"] == "write").count();
    assert_eq!(ends, 2);
    assert!(std::fs::metadata(env.work.join("big.txt")).unwrap().len() > 256 * 1024);
}

#[test]
fn files_list_is_rebuilt_from_the_journal_on_resume() {
    let env = Env::new("files-resume", file_steps(NOTES, LIB));
    env.config("[learn]\nenabled = false\n");
    let (script, _) = editor(&env);
    let mut d = tui(&env, &[], &script);
    play(
        &mut d,
        "wait \"ask construct\" 5000\n\
         type write the session notes\n\
         key enter\n\
         wait \"Done.\" 8000\n\
         gone \"esc to interrupt\" 3000\n\
         type /quit\n\
         key enter\n",
    );
    drop(d);
    let id = env.sessions().into_iter().next().unwrap();
    let mut d = tui(&env, &["--resume", &id], &script);
    play(
        &mut d,
        "wait \"Done.\" 8000\n\
         type /files\n\
         key enter\n\
         wait \"filter files by path\" 3000\n\
         expect \"lib.rs\"\n\
         expect \"notes.md\"\n\
         key esc\n\
         type /quit\n\
         key enter\n",
    );
    drop(d);
}
