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
    play(&mut d, &format!("wait \"ask construct\" 5000\ntype {body}\nwait \"wheel to scroll\" 3000\n"));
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
    play(&mut d, "wait \"z001\" 3000\n");
    let top = d.text();
    assert!(top.contains("z001"), "the wheel did not scroll the composer:\n{top}");
    // Moving the cursor to the start brings the first row back into view.
    play(&mut d, "key ctrl-a\nwait \"› z001\" 3000\n");
    let head = d.text();
    assert!(head.contains("› z001"), "the viewport did not follow the cursor to the start:\n{head}");
    // And moving it to the end brings the newest row back.
    play(&mut d, "key ctrl-e\nwait \"z200\" 3000\n");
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
fn a_large_paste_collapses_to_a_chip_and_sends_the_whole_text() {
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
    let body: String = (1..=30)
        .map(|i| format!("pasted line {i:02} with enough words to fill the block"))
        .collect::<Vec<_>>()
        .join("\n");
    let script = format!(
        "wait \"ask construct\" 5000\ntype \"note: \"\npaste \"{}\"\ntype \" summarize this\"\nwait \"pasted text\" 3000\nwait \"30 lines\" 2000\nexpect-style \"(#1)\" fg=#7aa2f7 bg=#24283b bold\nkey enter\nwait \"got it\" 5000\n",
        body.replace('\n', "\\n")
    );
    play(&mut d, &script);
    let screen = d.text();
    assert!(!screen.contains("pasted line 01"), "the body spilled into the composer:\n{screen}");
    assert!(screen.contains("note: (#1) summarize this"), "the chip or surrounding text is missing:\n{screen}");
    let reqs = env.requests();
    let user = reqs[0]["messages"].as_array().unwrap().iter().rev().find(|m| m["role"] == "user").unwrap()["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(user.contains("note: "), "typed prefix missing: {user}");
    assert!(user.contains("pasted line 01") && user.contains("pasted line 30"), "full paste missing: {user}");
    assert!(user.contains("summarize this"), "typed suffix missing: {user}");
    assert!(!user.contains("(#1)"), "the chip label leaked to the model: {user}");
}
