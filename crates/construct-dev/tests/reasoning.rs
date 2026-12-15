//! Reasoning visibility (#522) from the user's side: the default `summary`
//! keeps the thought text out of the transcript while still settling to a
//! `✻ thought for` line, `alt-t` and `/thinking` hide and show it
//! independently of the `alt+o` tool expansion, and the thought stays in the
//! journal whatever the screen shows.

use crate::common::*;
use construct_dev::drive;
use serde_json::json;

/// A thought distinctive enough that its presence or absence on screen is
/// unambiguous, and never typed by the prompt.
const THOUGHT: &str = "pondering the answer quietly";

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

/// The default is `summary`: the thought text never reaches the transcript,
/// but a settled `✻ thought for` line does, and the thought is kept in the
/// journal. `alt-t` hides that line and brings it back; `/thinking <mode>`
/// sets a level; an unknown level is refused.
#[test]
fn reasoning_summary_hides_chatter_and_the_toggle_controls_it() {
    let env = Env::new(
        "reasoning-visibility",
        json!({ "steps": [
            { "reasoning": THOUGHT, "text": "the answer is 42" }
        ] }),
    );
    env.config("[learn]\nenabled = false\n");

    let mut d = tui(&env, 100, 30);
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {}\n\
             type what is the answer\nkey enter\n\
             wait \"the answer is 42\" {}\nsettle 250 3000\n",
            budget(5000),
            budget(8000)
        ),
    );

    // summary: the settled line is there, the thought text is not.
    let screen = d.text();
    assert!(screen.contains("thought for"), "summary settles to one line:\n{screen}");
    assert!(!screen.contains("pondering"), "summary hides the thought text:\n{screen}");

    // The thought is in the journal regardless of what the screen shows.
    let journaled: Vec<String> = env
        .journal()
        .into_iter()
        .filter(|r| r.ty == "assistant")
        .filter_map(|r| r.payload["message"]["reasoning"].as_str().map(str::to_string))
        .collect();
    assert!(journaled.iter().any(|t| t.contains(THOUGHT)), "the journal keeps the thought: {journaled:?}");

    // alt-t hides the settled line; alt-t again brings it back.
    play(&mut d, &format!("key alt-t\ngone \"thought for\" {}\n", budget(3000)));
    let screen = d.text();
    assert!(!screen.contains("thought for"), "alt-t hides the summary line:\n{screen}");
    play(&mut d, &format!("key alt-t\nwait \"thought for\" {}\n", budget(3000)));

    // `/thinking expanded` shows the whole thought inline.
    play(
        &mut d,
        &format!(
            "type /thinking expanded\ngone \"▸\" {}\nkey enter\nwait \"pondering\" {}\n",
            budget(3000),
            budget(3000)
        ),
    );
    let screen = d.text();
    assert!(screen.contains(THOUGHT), "expanded shows the thought:\n{screen}");

    // `/thinking hidden` takes it away again.
    play(
        &mut d,
        &format!(
            "type /thinking hidden\ngone \"▸\" {}\nkey enter\ngone \"pondering\" {}\n",
            budget(3000),
            budget(3000)
        ),
    );
    let screen = d.text();
    assert!(!screen.contains(THOUGHT) && !screen.contains("thought for"), "hidden shows no reasoning:\n{screen}");

    // An unknown level is refused and changes nothing.
    play(
        &mut d,
        &format!(
            "type /thinking verbose\ngone \"▸\" {}\nkey enter\nwait \"not a mode: verbose\" {}\n",
            budget(3000),
            budget(3000)
        ),
    );
    let screen = d.text();
    assert!(screen.contains("usage: /thinking"), "the refusal shows usage:\n{screen}");
    assert!(!screen.contains(THOUGHT), "the refusal changes nothing:\n{screen}");

    d.kill();
}
