//! Permission prompts end to end: the real binary in a pty with a scripted
//! model, reaching for paths the sandbox keeps it from. What is asserted is
//! what the person sees and presses, what the model gets back, and what the
//! journal and `config.toml` end up holding.

use crate::common::*;

use construct_dev::drive;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The TUI on a pty in the env's work dir.
fn tui(env: &Env, extra: &[(&str, &str)]) -> drive::Driver {
    let mut vars = env.env();
    vars.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    drive::Driver::spawn(&[construct().display().to_string()], &vars, Some(env.work.to_str().unwrap()), 110, 34)
        .unwrap()
}

fn quit(d: &mut drive::Driver) {
    d.send(b"/quit\r").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
}

/// `cat` of a path the command only works out when it runs, so nothing
/// before it can see the path: only the denial in its output names it.
fn hidden_cat(p: &Path) -> String {
    let octal: String = p.display().to_string().bytes().map(|b| format!("\\{b:03o}")).collect();
    format!("cat \"$(printf '{octal}')\"")
}

/// Where a test's file outside the work dir will be (known before its `Env`
/// exists, because the scripted model has to name it).
fn outside_path(test: &str, name: &str) -> PathBuf {
    Env::dir_for(test).join("outside").join(name)
}

fn make(p: &Path, content: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

fn read_call(p: &Path) -> Value {
    json!({ "call": "read", "args": { "path": p.display().to_string() } })
}

/// What the model was told about each tool call, in order.
/// Tool results in the agent's last request. A learner may call the model
/// after it (no tools: a side call), so that one doesn't count.
fn results(env: &Env) -> Vec<String> {
    let last = env.requests().into_iter().rev().find(|r| r["tools"].as_array().is_some_and(|t| !t.is_empty())).unwrap();
    last["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| m["content"].as_str().unwrap_or("").to_string())
        .collect()
}

fn access_rows(env: &Env) -> Vec<Value> {
    env.journal().into_iter().filter(|r| r.ty == "access").map(|r| r.payload).collect()
}

#[test]
fn once_lets_one_call_through_session_lets_the_rest_through() {
    let file = outside_path("perm-once-session", "a.txt");
    let env = Env::new(
        "perm-once-session",
        json!({ "steps": [read_call(&file), read_call(&file), read_call(&file), { "text": "all done" }] }),
    );
    make(&file, "alpha\n");
    let mut d = tui(&env, &[]);
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {}
type read it
key enter
wait "PERMISSION" {}
wait "Allow once" {}
wait "session" {}
wait "deny" {}
wait "a.txt" {}
sleep 600
type y
wait "allowed once" {}
wait "PERMISSION" {}
sleep 600
type s
wait "allowed for this session" {}
wait "all done" {}
gone "PERMISSION" 500
"#,
            budget(3000),
            budget(5000),
            budget(3000),
            budget(3000),
            budget(3000),
            budget(3000),
            budget(5000),
            budget(5000),
            budget(5000),
            budget(3000)
        ),
    );
    quit(&mut d);
    // Once did not carry over (the second read asked again); the session
    // grant covered the third without a question.
    let got = results(&env);
    assert!(got.iter().all(|r| r.contains("alpha")), "{got:?}");
    let rows = access_rows(&env);
    let decisions: Vec<&str> = rows.iter().map(|r| r["decision"].as_str().unwrap()).collect();
    assert_eq!(decisions, ["once", "session"], "{rows:?}");
    assert_eq!(rows[0]["tool"], "read");
    assert_eq!(rows[0]["access"], "read");
    // Nothing was written to config.
    assert!(!env.home.join("config.toml").exists());
}

/// What the panel promises to look like: the selected choice's label a filled
/// bar that moves with left/right, the legend colored by consequence. Text
/// alone can't see any of it.
#[test]
fn the_prompt_colors_choices_by_consequence_and_fills_the_selected_row() {
    let file = outside_path("perm-styled", "c.txt");
    let env = Env::new("perm-styled", json!({ "steps": [read_call(&file), { "text": "all done" }] }));
    make(&file, "charlie\n");
    let image = env.dir.join("prompt.svg");
    let mut d = tui(&env, &[]);
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {}
type read it
key enter
wait "PERMISSION" {}
sleep 600
expect-style "PERMISSION" fg=#1a1b26 bold
expect-style "Allow once" fg=#9ece6a bg=#2c3048 bold
expect-style "session" fg=#9ece6a bg=default !bold
expect-style "always" fg=#e0af68 bg=default
expect-style "deny" fg=#f7768e bg=default
key right
sleep 100
expect-style "Allow for this session" fg=#9ece6a bg=#2c3048 bold
image {}
key enter
wait "all done" {}
"#,
            budget(3000),
            budget(5000),
            image.display(),
            budget(5000)
        ),
    );
    quit(&mut d);
    assert_eq!(access_rows(&env)[0]["decision"], "session");
    let svg = std::fs::read_to_string(&image).unwrap();
    assert!(svg.starts_with("<svg") && svg.contains("fill=\"#2c3048\""), "{svg}");
}

/// #515: a command taller than the panel scrolls with the position indicator,
/// while the choices stay pinned; the scroll keys never answer the prompt.
#[test]
fn a_long_flagged_command_scrolls_with_the_choices_pinned() {
    let env = Env::new(
        "perm-scroll",
        json!({ "steps": [
            { "call": "bash", "args": { "command": format!("git reset --hard {}", "payload ".repeat(600)) } },
            { "text": "all done" }
        ] }),
    );
    let mut d = tui(&env, &[]);
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {}
type reset it
key enter
wait "PERMISSION" {}
wait "A shell command was flagged for review:" {}
wait "rows 1-" {}
wait "Allow and run once" {}
wait "deny" {}
sleep 600
key down
key down
wait "rows 3-" {}
key pgdn
wait "rows 8-" {}
key pgup
wait "rows 3-" {}
key end
key home
wait "rows 1-" {}
type n
wait "denied" {}
wait "all done" {}
"#,
            budget(3000),
            budget(8000),
            budget(3000),
            budget(3000),
            budget(3000),
            budget(3000),
            budget(3000),
            budget(3000),
            budget(3000),
            budget(3000),
            budget(3000),
            budget(5000)
        ),
    );
    quit(&mut d);
    let rows = access_rows(&env);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0]["decision"], "deny");
    assert!(results(&env)[0].contains("declined"), "{}", results(&env)[0]);
}

#[test]
fn deny_tells_the_model_and_always_writes_the_path_to_config() {
    let file = outside_path("perm-deny-always", "b.txt");
    let env =
        Env::new("perm-deny-always", json!({ "steps": [read_call(&file), read_call(&file), { "text": "all done" }] }));
    make(&file, "bravo\n");
    env.config("# my settings\nmodel = \"test-model\"\n");
    let mut d = tui(&env, &[]);
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {}
type read it
key enter
wait "PERMISSION" {}
sleep 600
type n
wait "denied" {}
wait "PERMISSION" {}
sleep 600
type a
wait "all done" {}
"#,
            budget(3000),
            budget(5000),
            budget(3000),
            budget(5000),
            budget(5000)
        ),
    );
    quit(&mut d);
    let got = results(&env);
    assert!(got[0].contains("blocked by the sandbox") && got[0].contains("declined"), "{}", got[0]);
    assert!(got[1].contains("bravo"), "{}", got[1]);
    let rows = access_rows(&env);
    let decisions: Vec<&str> = rows.iter().map(|r| r["decision"].as_str().unwrap()).collect();
    assert_eq!(decisions, ["deny", "always"], "{rows:?}");

    // The file is the user's: their comment and key are still there, and the
    // entry is exactly the path.
    let cfg = std::fs::read_to_string(env.home.join("config.toml")).unwrap();
    assert!(cfg.starts_with("# my settings\nmodel = \"test-model\""), "{cfg}");
    let want = file.canonicalize().unwrap().display().to_string();
    assert!(cfg.contains("[sandbox]") && cfg.contains(&format!("allow_read = [\"{want}\"]")), "{cfg}");

    // A later session starts with it: no question, and headless works too.
    let env2 = Env::new("perm-deny-always-2", json!({ "steps": [read_call(&file), { "text": "fine" }] }));
    std::fs::create_dir_all(&env2.home).unwrap();
    std::fs::copy(env.home.join("config.toml"), env2.home.join("config.toml")).unwrap();
    let out = env2.run(&["run", "--json", "--no-learn", "read it"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(results(&env2)[0].contains("bravo"));
}

#[test]
fn a_headless_run_still_denies_and_records_no_decision_nobody_made() {
    let file = outside_path("perm-headless", "c.txt");
    let env = Env::new("perm-headless", json!({ "steps": [read_call(&file), { "text": "ok" }] }));
    make(&file, "charlie\n");
    let out = env.run(&["run", "--json", "--no-learn", "read it"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(results(&env)[0].starts_with("Error: blocked by the sandbox"), "{}", results(&env)[0]);
    assert!(access_rows(&env).is_empty());
}

#[test]
fn a_shell_command_the_sandbox_stopped_is_offered_again_with_the_path() {
    let file = outside_path("perm-shell", "d.txt");
    // Built at run time, so it can't be seen before the command runs: only
    // the denial in its output names it.
    let cmd = hidden_cat(&file);
    let env = Env::new(
        "perm-shell",
        json!({ "steps": [{ "call": "shell", "args": { "command": cmd } }, { "text": "all done" }] }),
    );
    make(&file, "delta\n");
    let mut d = tui(&env, &[]);
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {}
type cat it
key enter
wait "PERMISSION" {}
wait "A shell command was blocked" {}
wait "runs the command again" {}
wait "d.txt" {}
sleep 600
type y
wait "all done" {}
"#,
            budget(3000),
            budget(8000),
            budget(3000),
            budget(3000),
            budget(3000),
            budget(5000)
        ),
    );
    quit(&mut d);
    let got = results(&env);
    assert!(got[0].contains("delta") && !got[0].contains("exit"), "the rerun succeeded: {}", got[0]);
    let rows = access_rows(&env);
    assert_eq!((rows[0]["tool"].as_str(), rows[0]["decision"].as_str()), (Some("bash"), Some("once")));
    assert_eq!(rows[0]["paths"][0].as_str(), Some(file.canonicalize().unwrap().to_str().unwrap()));
}

#[test]
fn gnupg_is_never_offered_and_the_model_is_told_why() {
    let home = Env::dir_for("perm-protected").join("fakehome");
    let key = home.join(".gnupg/secring.gpg");
    let env = Env::new("perm-protected", json!({ "steps": [read_call(&key), { "text": "all done" }] }));
    make(&key, "PRIVATE\n");
    let mut d = tui(&env, &[("HOME", home.to_str().unwrap())]);
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {}
type read it
key enter
wait "all done" {}
gone "PERMISSION" 300
"#,
            budget(3000),
            budget(5000)
        ),
    );
    quit(&mut d);
    let got = results(&env);
    assert!(got[0].contains("protected") && !got[0].contains("PRIVATE"), "{}", got[0]);
    assert!(access_rows(&env).is_empty());
}

#[test]
fn ssh_keys_are_offered_as_the_ssh_folder_and_work_once_approved() {
    let test = "perm-ssh";
    let home = Env::dir_for(test).join("fakehome");
    let key = home.join(".ssh/id_ed25519");
    let cmd = hidden_cat(&key);
    let env = Env::new(
        test,
        json!({ "steps": [
            read_call(&key),
            { "call": "bash", "args": { "command": cmd } },
            { "text": "all done" }
        ] }),
    );
    make(&key, "KEYMATERIAL\n");
    let mut d = tui(&env, &[("HOME", home.to_str().unwrap())]);
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {}
type read it
key enter
wait "PERMISSION" {}
wait "read is blocked by the sandbox" {}
wait "this path" {}
sleep 600
type y
wait "PERMISSION" {}
wait ".ssh" {}
wait "A shell command was blocked" {}
sleep 600
type y
wait "all done" {}
"#,
            budget(3000),
            budget(8000),
            budget(3000),
            budget(3000),
            budget(3000),
            budget(3000),
            budget(5000),
            budget(5000)
        ),
    );
    quit(&mut d);
    let got = results(&env);
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(got.iter().all(|r| r.contains("KEYMATERIAL")), "{got:?}");
    let rows = access_rows(&env);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0]["tool"], "read");
    assert_eq!(rows[1]["tool"], "bash");
    let ssh = key.parent().unwrap().canonicalize().unwrap();
    assert_eq!(rows[1]["paths"][0].as_str(), ssh.to_str());
}

#[test]
fn ssh_session_approval_covers_later_ssh_calls_without_prompting_again() {
    let test = "perm-ssh-session";
    let home = Env::dir_for(test).join("fakehome");
    let key = home.join(".ssh/id_ed25519");
    let cmd = hidden_cat(&key);
    let env = Env::new(
        test,
        json!({ "steps": [
            { "call": "bash", "args": { "command": cmd } },
            { "call": "bash", "args": { "command": cmd } },
            { "text": "all done" }
        ] }),
    );
    make(&key, "KEYMATERIAL\n");
    let mut d = tui(&env, &[("HOME", home.to_str().unwrap())]);
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {}
type ssh twice
key enter
wait "PERMISSION" {}
wait "A shell command was blocked" {}
sleep 600
type s
wait "all done" {}
"#,
            budget(3000),
            budget(8000),
            budget(3000),
            budget(5000)
        ),
    );
    quit(&mut d);
    let got = results(&env);
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(got.iter().all(|r| r.contains("KEYMATERIAL")), "{got:?}");
    let rows = access_rows(&env);
    assert_eq!(rows.len(), 1, "later ssh calls must not prompt again: {rows:?}");
    assert_eq!(rows[0]["decision"], "session");
    let ssh = key.parent().unwrap().canonicalize().unwrap();
    assert_eq!(rows[0]["paths"][0].as_str(), ssh.to_str());
}

#[test]
fn an_ssh_folder_in_allow_read_opens_keys_headlessly() {
    let test = "perm-ssh-config";
    let home = Env::dir_for(test).join("fakehome");
    let key = home.join(".ssh/id_ed25519");
    let env = Env::new(test, json!({ "steps": [read_call(&key), { "text": "fine" }] }));
    make(&key, "KEYMATERIAL\n");
    env.config("[sandbox]\nallow_read = [\"~/.ssh\"]\n");
    let out = env.run_with(&[("HOME", home.to_str().unwrap())], &["run", "--json", "--no-learn", "read it"]);
    assert!(out.status.success(), "{}", text(&out));
    assert!(results(&env)[0].contains("KEYMATERIAL"), "{:?}", results(&env));
}

#[test]
fn esc_dismisses_the_question_with_the_turn() {
    let file = outside_path("perm-esc", "e.txt");
    let env = Env::new("perm-esc", json!({ "steps": [read_call(&file), { "text": "back again" }] }));
    make(&file, "echo\n");
    let mut d = tui(&env, &[]);
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {}
type read it
key enter
wait "PERMISSION" {}
key esc
gone "PERMISSION" {}
wait "interrupted" {}
"#,
            budget(3000),
            budget(5000),
            budget(3000),
            budget(3000)
        ),
    );
    quit(&mut d);
}

#[test]
fn tab_switches_the_scope_to_the_folder_so_its_siblings_pass() {
    let (a, b) = (outside_path("perm-folder", "a.txt"), outside_path("perm-folder", "b.txt"));
    let env = Env::new("perm-folder", json!({ "steps": [read_call(&a), read_call(&b), { "text": "all done" }] }));
    make(&a, "first\n");
    make(&b, "second\n");
    let mut d = tui(&env, &[]);
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {}
type read both
key enter
wait "PERMISSION" {}
expect "this path"
expect "its whole folder"
sleep 600
key tab
sleep 100
type s
wait "all done" {}
gone "PERMISSION" 300
"#,
            budget(3000),
            budget(5000),
            budget(5000)
        ),
    );
    quit(&mut d);
    let got = results(&env);
    assert!(got[0].contains("first") && got[1].contains("second"), "{got:?}");
    let rows = access_rows(&env);
    assert_eq!(rows.len(), 1, "the sibling needed no question: {rows:?}");
    assert_eq!(rows[0]["paths"][0].as_str(), Some(a.parent().unwrap().canonicalize().unwrap().to_str().unwrap()));
}

#[test]
fn approving_the_sessions_own_directory_read_once_gives_the_listing() {
    let dir = outside_path("perm-dir-once", "listing");
    let env = Env::new("perm-dir-once", json!({ "steps": [read_call(&dir), { "text": "all done" }] }));
    make(&dir.join("alpha.txt"), "a\n");
    let mut d = tui(&env, &[]);
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {}
type read it
key enter
wait "PERMISSION" {}
sleep 600
type y
wait "all done" {}
"#,
            budget(3000),
            budget(10000),
            budget(10000)
        ),
    );
    quit(&mut d);
    assert!(results(&env)[0].contains("alpha.txt"), "{:?}", results(&env));
}

#[test]
fn a_shell_command_naming_an_outside_path_asks_before_it_runs() {
    let dir = outside_path("perm-shell-ahead", "sibling");
    let cmd = format!("ls {} 2>/dev/null || echo \"Directory does not exist\"", dir.display());
    let env = Env::new(
        "perm-shell-ahead",
        json!({ "steps": [{ "call": "shell", "args": { "command": cmd } }, { "text": "all done" }] }),
    );
    make(&dir.join("other.txt"), "more\n");
    let mut d = tui(&env, &[]);
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {}
type list the sibling
key enter
wait "PERMISSION" {}
expect "wants to read paths outside the sandbox"
expect "Allow and run the command"
gone "runs the command again" 100
sleep 600
type y
wait "all done" {}
"#,
            budget(3000),
            budget(8000),
            budget(5000)
        ),
    );
    quit(&mut d);
    let got = results(&env);
    assert!(got[0].contains("other.txt") && !got[0].contains("does not exist"), "{}", got[0]);
    assert!(!got[0].contains("[sandbox:"), "{}", got[0]);
    let rows = access_rows(&env);
    assert_eq!((rows[0]["tool"].as_str(), rows[0]["decision"].as_str()), (Some("bash"), Some("once")));
}

/// #64: headless, nobody can be asked, and the commands hide their errors
/// the way models write them. The model is still told what the sandbox kept
/// from it, and from the third blocked call in a turn to stop and ask.
#[test]
fn hidden_sandbox_denials_still_reach_the_model_and_a_hunt_is_stopped() {
    let dir = outside_path("perm-shell-hidden", "ptest");
    let shell = |cmd: String| json!({ "call": "shell", "args": { "command": cmd } });
    let env = Env::new("perm-shell-hidden", json!({ "steps": [] }));
    let skill = env.home.join("skills/demo/SKILL.md");
    let steps = json!({ "steps": [
        shell(format!("cat {}", skill.display())),
        shell(format!("ls -la {} 2>/dev/null || echo \"ptest dir does not exist\"", dir.display())),
        shell("find / -maxdepth 1 -name nothing-here 2>/dev/null".into()),
        shell(format!("ls -la {} 2>/dev/null", env.home.display())),
        // Past the stop: named outside, so not run at all (the marker stays unmade).
        shell(format!("touch ran-anyway; ls {} 2>/dev/null", dir.display())),
        // Nothing outside named: runs as ever.
        shell("echo still-works".into()),
        { "text": "all done" }
    ]});
    let env = Env::new("perm-shell-hidden", steps);
    make(&skill, "---\nname: demo\n---\nskill body\n");
    make(&dir.join("notes.txt"), "n\n");
    let out = env.run(&["run", "--json", "--no-learn", "find my notes"]);
    assert!(out.status.success(), "{}", text(&out));
    let got = results(&env);
    // A skill's own files are readable by the shell.
    assert!(got[0].contains("skill body") && !got[0].contains("[sandbox:"), "{}", got[0]);
    // Exit 0, the error thrown away, and a fallback that isn't true.
    assert!(got[1].contains("ptest dir does not exist"), "{}", got[1]);
    assert!(got[1].contains("is outside the sandbox") && got[1].contains("doesn't mean it isn't there"), "{}", got[1]);
    assert!(got[2].contains("only the workspace, system paths and toolchains are visible under /"), "{}", got[2]);
    assert!(!got[2].contains("Stop searching"), "{}", got[2]);
    assert!(got[3].contains("construct's own files") && got[3].contains("skill_manage"), "{}", got[3]);
    // Named by the history crate's source, not by core (#271).
    assert!(got[3].contains("past sessions are in journal_query"), "{}", got[3]);
    assert!(got[3].contains("3 shell calls this turn were blocked") && got[3].contains("ask the user"), "{}", got[3]);
    assert!(got[4].contains("not run") && got[4].contains("ask the user"), "{}", got[4]);
    assert!(!env.work.join("ran-anyway").exists(), "a refused command must not run");
    assert!(got[5].contains("still-works") && !got[5].contains("[sandbox:"), "{}", got[5]);
    assert!(access_rows(&env).is_empty(), "nobody was asked");
    // The same, as data for scorers: one row per blocked call, the stop from the third.
    let boxed: Vec<Value> = env
        .journal()
        .into_iter()
        .filter(|r| r.ty == "tool_end" && r.payload["name"] == "bash")
        .filter_map(|r| r.payload["data"].get("sandbox").cloned())
        .collect();
    assert_eq!(boxed.len(), 4, "{boxed:?}");
    assert_eq!(boxed.iter().map(|b| b["stop"] == true).collect::<Vec<_>>(), [false, false, true, true]);
    assert_eq!(boxed[3]["refused"], true);
}

fn shell(cmd: String) -> Value {
    json!({ "call": "shell", "args": { "command": cmd } })
}

/// `bash` results' sandbox data in the journal, in order.
fn sandbox_data(env: &Env) -> Vec<Value> {
    env.journal()
        .into_iter()
        .filter(|r| r.ty == "tool_end" && r.payload["name"] == "bash")
        .filter_map(|r| r.payload["data"].get("sandbox").cloned())
        .collect()
}

/// ADR 0111: code in a heredoc, a search pattern and a path the command was
/// not refused are no blocks, so however many there are, the next command
/// runs. Each of these was counted, or refused, in a real session.
#[test]
fn harmless_commands_never_trip_the_stop() {
    let dir = outside_path("perm-shell-harmless", "seen");
    let heredoc = "cat > server.py <<'EOF'\nif p == '/':\n    half = n / 2\nEOF\necho wrote";
    let env = Env::new(
        "perm-shell-harmless",
        json!({ "steps": [
            shell(heredoc.into()),
            shell(format!("grep -c '{}' server.py || echo none", dir.display())),
            shell("echo 'Permission denied / retry'".into()),
            shell(format!("echo {}", dir.display())),
            shell(format!("echo {}", dir.display())),
            shell(format!("echo {}", dir.display())),
            shell(format!("touch ran; echo {}", dir.display())),
            { "text": "ok" }
        ] }),
    );
    make(&dir.join("x"), "x\n");
    let out = env.run(&["run", "--json", "--no-learn", "write a server"]);
    assert!(out.status.success(), "{}", text(&out));
    let got = results(&env);
    for r in &got[..3] {
        assert!(!r.contains("[sandbox:"), "{r}");
    }
    assert!(env.work.join("ran").exists(), "{}", got[6]);
    let boxed = sandbox_data(&env);
    assert_eq!(boxed.len(), 4, "the paths are still mentioned: {boxed:?}");
    assert!(boxed.iter().all(|b| b["blocked_this_turn"] == 0 && b["stop"] == false), "{boxed:?}");
}

/// #553: `| head` turns the sandbox's denial into exit 0, so there is
/// nothing to ask about and run again, but the model is still told which
/// path was refused, and the call counts as a block.
#[test]
fn a_denial_a_pipe_hides_still_names_the_path() {
    let file = outside_path("perm-shell-piped", "e.txt");
    let cmd = format!("{} 2>&1 | head -5", hidden_cat(&file));
    let env = Env::new("perm-shell-piped", json!({ "steps": [shell(cmd), { "text": "ok" }] }));
    make(&file, "echo\n");
    let out = env.run(&["run", "--json", "--no-learn", "cat it"]);
    assert!(out.status.success(), "{}", text(&out));
    let real = file.canonicalize().unwrap();
    let got = results(&env);
    assert!(got[0].contains(&format!("{} is outside the sandbox", real.display())), "{}", got[0]);
    let boxed = sandbox_data(&env);
    assert_eq!(boxed.len(), 1, "{boxed:?}");
    assert_eq!(boxed[0]["outside"][0].as_str(), Some(real.to_str().unwrap()));
    assert_eq!(boxed[0]["blocked_this_turn"], 1);
}

/// #553: a write refused on a path the policy can read says nothing about
/// writing ("bash: /x/new.txt: Permission denied"), yet reading can't be what
/// failed, so the user is asked to let the command write there: in the
/// folder, since the file isn't there yet. The shell reporting it is not asked about.
#[test]
fn a_write_refused_on_a_readable_path_asks_to_write() {
    let dir = outside_path("perm-shell-readonly", "shelf");
    let target = dir.join("new.txt");
    let cmd = format!("echo hi > {}", target.display());
    let env = Env::new("perm-shell-readonly", json!({ "steps": [shell(cmd), { "text": "all done" }] }));
    make(&dir.join("keep.txt"), "k\n");
    env.config(&format!("[sandbox]\nallow_read = [\"{}\"]\n", dir.display()));
    let mut d = tui(&env, &[]);
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {}
type write it
key enter
wait "PERMISSION" {}
expect "It tried to write to"
expect "shelf"
sleep 600
type y
wait "all done" {}
"#,
            budget(3000),
            budget(8000),
            budget(5000)
        ),
    );
    quit(&mut d);
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "hi\n", "the rerun wrote it");
    let rows = access_rows(&env);
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!((rows[0]["access"].as_str(), rows[0]["decision"].as_str()), (Some("write"), Some("once")));
    assert_eq!(rows[0]["paths"], json!([dir.canonicalize().unwrap()]));
}

/// #553: past the stop-after breaker (#64), a path the user already said yes
/// to, even once, is still asked about; a path never approved is still
/// refused without running.
#[test]
fn past_the_stop_a_path_approved_earlier_still_prompts() {
    let dir = outside_path("perm-shell-breaker", "sibling");
    let never = outside_path("perm-shell-breaker", "elsewhere");
    let env = Env::new("perm-shell-breaker", json!({ "steps": [] }));
    let steps = json!({ "steps": [
        shell(format!("ls {}", dir.display())),
        // Three blocks that never offer a prompt: `/` twice, then construct's home.
        shell("find / -maxdepth 1 -name nothing-here 2>/dev/null".into()),
        shell("find / -maxdepth 1 -name nothing-else 2>/dev/null".into()),
        shell(format!("ls -la {} 2>/dev/null", env.home.display())),
        shell(format!("ls {}", dir.display())),
        shell(format!("touch ran-anyway; ls {}", never.display())),
        { "text": "all done" }
    ]});
    let env = Env::new("perm-shell-breaker", steps);
    make(&dir.join("other.txt"), "more\n");
    make(&never.join("x.txt"), "x\n");
    let mut d = tui(&env, &[]);
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {}
type list the sibling
key enter
wait "PERMISSION" {}
sleep 600
type y
wait "allowed once" {}
wait "PERMISSION" {}
expect "Allow and run the command"
sleep 600
type y
wait "all done" {}
"#,
            budget(3000),
            budget(8000),
            budget(5000),
            budget(8000),
            budget(5000)
        ),
    );
    quit(&mut d);
    let got = results(&env);
    assert!(got[0].contains("other.txt"), "{}", got[0]);
    assert!(got[3].contains("3 shell calls this turn were blocked"), "{}", got[3]);
    assert!(got[4].contains("other.txt") && !got[4].contains("not run"), "approved, so asked again: {}", got[4]);
    assert!(got[5].contains("not run") && got[5].contains("ask the user"), "never approved: {}", got[5]);
    assert!(!env.work.join("ran-anyway").exists(), "a refused command must not run");
    let decisions: Vec<String> =
        access_rows(&env).iter().map(|r| r["decision"].as_str().unwrap().to_string()).collect();
    assert_eq!(decisions, ["once", "once"]);
}

/// #553: a bare command whose `PATH` entry is a symlink to somewhere outside
/// the sandbox fails as "command not found" (macOS) or "Permission denied" on
/// the link (Linux); either way the model is told the target is outside.
#[test]
fn a_bare_command_symlinked_outside_names_its_target() {
    let target = outside_path("perm-shell-symlink", "app/tool553");
    let env =
        Env::new("perm-shell-symlink", json!({ "steps": [shell("tool553 2>&1 | head -3".into()), { "text": "ok" }] }));
    make(&target, "#!/bin/sh\necho tool-ran\n");
    std::fs::set_permissions(&target, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let bin = env.work.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(&target, bin.join("tool553")).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let out = env.run_with(&[("PATH", &path)], &["run", "--json", "--no-learn", "run the tool"]);
    assert!(out.status.success(), "{}", text(&out));
    let got = results(&env);
    let real = target.canonicalize().unwrap();
    assert!(!got[0].contains("tool-ran"), "the sandbox kept it from running: {}", got[0]);
    assert!(got[0].contains(&format!("{} is outside the sandbox", real.display())), "{}", got[0]);
}

/// A fake `brew` in `prefix/bin`: it writes under the prefix, and when it
/// can't, says what brew says, ownership advice and all.
fn fake_brew(prefix: &Path) {
    let script = "#!/bin/sh\nprefix=$(cd \"$(dirname \"$0\")/..\" && pwd -P)\n\
                  if mkdir -p \"$prefix/Cellar/$2\" 2>/dev/null && touch \"$prefix/Cellar/$2/INSTALL_RECEIPT\" 2>/dev/null; then\n\
                  echo \"==> Pouring $2\"; exit 0; fi\n\
                  echo 'Error: The following directories are not writable by your user:'\n\
                  echo \"$prefix/Cellar\"\necho\n\
                  echo 'You should change the ownership of these directories to your user.'\n\
                  echo \"  sudo chown -R $(whoami) $prefix/Cellar\"\nexit 1\n";
    make(&prefix.join("bin/brew"), script);
    std::fs::set_permissions(prefix.join("bin/brew"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::create_dir_all(prefix.join("Cellar")).unwrap();
}

/// `PATH` with `prefix/bin` first, as Homebrew's shell setup leaves it.
fn brew_path(prefix: &Path) -> String {
    format!("{}:{}", prefix.join("bin").display(), std::env::var("PATH").unwrap())
}

/// #554: brew blames file ownership and suggests `chown`; the model is told
/// the sandbox refused the write, in a note that names no such command.
#[test]
fn brew_refused_by_the_sandbox_is_not_an_ownership_problem() {
    let prefix = outside_path("perm-brew-hint", "homebrew");
    let env = Env::new("perm-brew-hint", json!({ "steps": [shell("brew install pipx".into()), { "text": "ok" }] }));
    fake_brew(&prefix);
    env.config(&format!("[sandbox]\nallow_read = [\"{}\"]\n", prefix.display()));
    let out = env.run_with(&[("PATH", &brew_path(&prefix))], &["run", "--json", "--no-learn", "install pipx"]);
    assert!(out.status.success(), "{}", text(&out));
    let got = results(&env);
    let (said, note) = got[0].split_once("[exit 1]").unwrap_or_else(|| panic!("{}", got[0]));
    assert!(said.contains("not writable by your user"), "brew's own output is kept: {said}");
    assert!(note.contains("not file ownership"), "{note}");
    assert!(!note.contains("chown"), "the note names no chown: {note}");
    assert!(!prefix.join("Cellar/pipx").exists());
}

/// #554: a write where the user's shell finds its programs (a prefix whose
/// `bin` is on `PATH`) is offered once only: a session grant would let every
/// later command plant a program the user runs outside the sandbox.
#[test]
fn a_write_under_a_path_directory_is_offered_once_only() {
    let prefix = outside_path("perm-brew-once", "homebrew");
    let env = Env::new(
        "perm-brew-once",
        json!({ "steps": [shell("brew install pipx".into()), shell("brew install jq".into()), { "text": "all done" }] }),
    );
    fake_brew(&prefix);
    env.config(&format!("[sandbox]\nallow_read = [\"{}\"]\n", prefix.display()));
    let mut d = tui(&env, &[("PATH", &brew_path(&prefix))]);
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {}
type install pipx
key enter
wait "PERMISSION" {}
expect "once only: your shell runs programs"
expect "[y] once"
gone "[s] session" 300
gone "[a] always" 300
sleep 600
type s
sleep 300
expect "PERMISSION"
type y
wait "allowed once" {}
wait "PERMISSION" {}
sleep 600
type n
wait "all done" {}
"#,
            budget(3000),
            budget(8000),
            budget(5000),
            budget(8000),
            budget(5000)
        ),
    );
    quit(&mut d);
    let got = results(&env);
    assert!(got[0].contains("Pouring pipx"), "approved once, the rerun installed: {}", got[0]);
    assert!(prefix.join("Cellar/pipx/INSTALL_RECEIPT").exists());
    assert!(!prefix.join("Cellar/jq").exists(), "once did not carry over to the next install");
    let decisions: Vec<String> =
        access_rows(&env).iter().map(|r| r["decision"].as_str().unwrap().to_string()).collect();
    assert_eq!(decisions, ["once", "deny"]);
    let config = std::fs::read_to_string(env.home.join("config.toml")).unwrap_or_default();
    assert!(!config.contains("allow_write"), "{config}");
}

/// Non-filesystem sandbox denials (`launchctl`, `kill`, macOS setuid `/bin/ps`)
/// get direct hints instead of filesystem/write-to-`/bin/bash` misdiagnoses.
#[test]
fn non_filesystem_shell_denials_give_direct_hints_and_never_blame_bin_paths() {
    let env = Env::new(
        "perm-non-fs-hints",
        json!({ "steps": [
            shell("echo '/bin/bash: line 1: /bin/ps: Operation not permitted' >&2; echo ok".into()),
            shell("echo '/bin/bash: line 1: kill: (31861) - Operation not permitted' >&2; exit 1".into()),
            shell("echo 'Could not kickstart service \"construct.hub.abc\": 1: Operation not permitted' >&2; exit 1".into()),
            { "text": "done" }
        ] }),
    );
    let out = env.run(&["run", "--json", "--no-learn", "check daemon"]);
    assert!(out.status.success(), "{}", text(&out));
    let got = results(&env);
    assert!(got[0].contains("pgrep -lf"), "ps denial should suggest pgrep -lf: {}", got[0]);
    assert!(!got[0].contains("couldn't write to it"), "ps must not be misdiagnosed as a write denial: {}", got[0]);
    assert!(got[1].contains("signaling processes"), "kill denial should explain signal block: {}", got[1]);
    assert!(!got[1].contains("/bin/bash is outside"), "kill must not blame /bin/bash: {}", got[1]);
    assert!(got[2].contains("launchctl/systemctl"), "launchctl denial should explain service block: {}", got[2]);
    assert!(!got[2].contains("Stop searching outside"), "ps must not trip the 3-block circuit breaker: {}", got[2]);
}

/// Routine non-zero shell exit codes render in amber with `exit N` and dimmed
/// output, visually distinct from real red sandbox/tool failures.
#[test]
fn tui_distinguishes_non_zero_shell_exit_from_sandbox_error() {
    let env = Env::new(
        "perm-tui-exit-style",
        json!({ "steps": [
            shell("echo probe-miss && false".into()),
            shell("echo 'Could not kickstart service \"x\": 1: Operation not permitted' >&2; exit 1".into()),
            { "text": "finished" }
        ] }),
    );
    let mut d = tui(&env, &[]);
    play(
        &mut d,
        &format!(
            r#"
wait "ask construct" {}
type check
key enter
wait "finished" {}
settle 200 2000
expect "exit 1"
expect-style "exit 1" fg=#e0af68
expect-style "probe-miss" fg=#6e7696
expect-style "launchctl/systemctl" fg=#f7768e
"#,
            budget(3000),
            budget(8000),
        ),
    );
    quit(&mut d);
}
