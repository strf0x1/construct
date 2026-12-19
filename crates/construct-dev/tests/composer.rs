//! The composer's bounded viewport for a large prompt (#551) and large-paste
//! chips: typed text wraps and scrolls in a capped field, while a bracketed
//! paste over the threshold becomes a numbered chip that expands on submit.

use crate::common::*;
use construct_dev::drive;
use serde_json::json;

fn play(d: &mut drive::Driver, script: &str) {
    let mut log = vec![];
    if let Err(e) = drive::run_script(d, script, &mut log) {
        panic!("{e:#}\n{}", String::from_utf8_lossy(&log));
    }
}

#[test]
fn a_long_typed_prompt_stays_in_a_bounded_composer_and_scrolls() {
    let env = Env::new("composer-large-paste", json!({"steps":[{"text":"unused"}]}));
    env.config("[learn]\nenabled = false\n");
    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        100,
        30,
    )
    .unwrap();
    let body: String = (1..=200).map(|i| format!("z{i:03} ")).collect();
    play(
        &mut d,
        &format!(
            "wait \"ask construct\" {w}\ntype {body}\nwait \"z200\" {slow}\nwait \"wheel to scroll\" {w}\n",
            w = budget(5000),
            slow = budget(10_000)
        ),
    );
    let screen = d.text();
    assert!(screen.contains("openrouter/free"), "status line pushed off by the paste:\n{screen}");
    assert!(screen.contains("z200"), "the newest pasted text is not visible:\n{screen}");
    assert!(!screen.contains("z001"), "the view should start at the end:\n{screen}");
    let input_rows = screen.lines().filter(|l| l.contains('z')).count();
    assert!(input_rows <= 3, "composer shows {input_rows} content rows, not a bounded viewport:\n{screen}");
    assert!(d.raw.windows(8).any(|w| w == b"\x1b[?1000h"), "the wheel needs mouse capture while the composer scrolls");
    // Wheel up over the composer (row 27 of 30, one-based) reveals earlier rows.
    for _ in 0..12 {
        d.send(b"\x1b[<64;50;27M").unwrap();
    }
    play(&mut d, &format!("wait \"z001\" {}\n", budget(5000)));
    let top = d.text();
    assert!(top.contains("z001"), "the wheel did not scroll the composer:\n{top}");
    // Moving the cursor to the start brings the first row back into view.
    play(&mut d, &format!("key ctrl-a\nwait \"› z001\" {}\n", budget(5000)));
    let head = d.text();
    assert!(head.contains("› z001"), "the viewport did not follow the cursor to the start:\n{head}");
    // And moving it to the end brings the newest row back.
    play(&mut d, &format!("key ctrl-e\nwait \"z200\" {}\n", budget(5000)));
    let tail = d.text();
    assert!(tail.contains("z200"), "the viewport did not follow the cursor to the end:\n{tail}");
    assert!(!tail.contains("z001"), "the viewport stayed pinned at the start:\n{tail}");
    // A short terminal still keeps the status line and the field inside it.
    play(&mut d, "resize 100 8\nsleep 200\n");
    let short = d.text();
    assert!(short.contains("openrouter/free"), "the status line overflowed a short terminal:\n{short}");
    assert!(short.contains("wheel to scroll"), "the indicator vanished on a short terminal:\n{short}");
}

#[test]
fn large_pastes_collapse_to_colored_blocks_and_reach_the_model_in_order() {
    let env = Env::new("composer-paste-chip", json!({"steps":[{"text":"got it"}]}));
    env.config("[learn]\nenabled = false\n");
    let mut d = drive::Driver::spawn(
        &[construct().display().to_string()],
        &env.env(),
        Some(env.work.to_str().unwrap()),
        100,
        30,
    )
    .unwrap();
    let first: String = (1..=30)
        .map(|i| format!("pasted line {i:02} with enough words to fill the block"))
        .collect::<Vec<_>>()
        .join("\n");
    let second: String = (1..=20)
        .map(|i| format!("second block {i:02} with enough words to fill the block"))
        .collect::<Vec<_>>()
        .join("\n");
    let script = format!(
        "wait \"ask construct\" {w}\ntype \"note: \"\npaste \"{first}\"\nwait \"30 lines\" {slow}\ntype \" and \"\npaste \"{second}\"\nwait \"20 lines\" {slow}\ntype \" summarize this\"\nwait \"summarize this\" {slow}\nexpect-style \"#1\" fg=#1a1b26 bg=#7aa2f7 bold\nexpect-style \"#2\" fg=#1a1b26 bg=#bb9af7 bold\nkey enter\nwait \"got it\" {w}\n",
        w = budget(5000),
        slow = budget(10_000),
        first = first.replace('\n', "\\n"),
        second = second.replace('\n', "\\n")
    );
    play(&mut d, &script);
    let screen = d.text();
    assert!(!screen.contains("pasted line 01"), "the body spilled into the composer:\n{screen}");
    assert!(screen.contains("note: #1 and #2 summarize this"), "the blocks or surrounding text are missing:\n{screen}");
    let reqs = env.requests();
    let user = reqs[0]["messages"].as_array().unwrap().iter().rev().find(|m| m["role"] == "user").unwrap()["content"]
        .as_str()
        .unwrap()
        .to_string();
    let pos = |needle: &str| user.find(needle).unwrap_or_else(|| panic!("missing {needle:?}: {user}"));
    assert!(pos("[Attachment #1: pasted text]") < pos("pasted line 01"));
    assert!(pos("pasted line 30") < pos("[/Attachment #1]"));
    assert!(pos("[/Attachment #1]") < pos(" and "));
    assert!(pos(" and ") < pos("[Attachment #2: pasted text]"));
    assert!(pos("[Attachment #2: pasted text]") < pos("second block 01"));
    assert!(pos("second block 20") < pos("[/Attachment #2]"));
    assert!(pos("[/Attachment #2]") < pos("summarize this"));
    assert!(!user.contains("(#1)"), "the old chip label leaked to the model: {user}");
}
