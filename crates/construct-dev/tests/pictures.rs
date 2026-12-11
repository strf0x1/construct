//! Inline pictures: `read` on a PNG tells the model what the file is, never
//! its pixels, and a TUI on a kitty-placeholder terminal sends the file to
//! the terminal once and draws it as placeholder cells under the tool line.

use crate::common::*;
use construct_dev::drive;
use serde_json::json;

/// A PNG header for a 40×20 image: all `read` and the TUI look at.
fn png() -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    b.extend(40u32.to_be_bytes());
    b.extend(20u32.to_be_bytes());
    b.extend(b"\x08\x06\0\0\0");
    b
}

fn read_png(name: &str, images: &str) -> (Env, drive::Driver) {
    let env =
        Env::new(name, json!({ "steps": [{ "call": "read", "args": { "path": "shot.png" } }, { "text": "looked" }] }));
    env.config("[learn]\nenabled = false\n");
    std::fs::write(env.work.join("shot.png"), png()).unwrap();
    let mut vars = env.env();
    vars.push(("CONSTRUCT_IMAGES".into(), images.into()));
    let mut d =
        drive::Driver::spawn(&[construct().display().to_string()], &vars, Some(env.work.to_str().unwrap()), 100, 30)
            .unwrap();
    let mut log = Vec::new();
    let script = "wait \"ask construct\" 5000\ntype show me the screenshot\nkey enter\nwait \"looked\" 10000\n";
    if let Err(e) = drive::run_script(&mut d, script, &mut log) {
        panic!("{e:#}\n{}", String::from_utf8_lossy(&log));
    }
    (env, d)
}

#[test]
fn a_png_is_sent_once_and_drawn_as_placeholders_while_the_model_gets_words() {
    let (env, mut d) = read_png("pictures-kitty", "kitty");
    let raw = String::from_utf8_lossy(&d.raw).into_owned();
    assert_eq!(raw.matches("\x1b_Ga=t,f=100,q=2,i=1,").count(), 1, "the file goes to the terminal once");
    assert!(raw.contains("\x1b_Ga=p,U=1,q=2,i=1,"), "with a virtual placement");
    assert!(d.text().contains('\u{10EEEE}'), "placeholder cells on screen:\n{}", d.text());

    let result = last_tool_result(env.requests().last().unwrap());
    assert!(result.contains("shot.png is a PNG image") && result.contains("40×20"), "{result}");
    assert!(result.contains("shown to the user in their terminal"), "the model knows the user sees it: {result}");
    assert!(!result.contains("PNG\r"), "no bytes reach the model: {result}");
    let end = env.journal().into_iter().find(|r| r.ty == "tool_end").expect("a tool_end row");
    assert_eq!(end.payload["data"]["image"]["mime"], "image/png", "{}", end.payload);
    d.kill();
}

#[test]
fn a_terminal_without_placeholders_gets_no_picture() {
    let (env, mut d) = read_png("pictures-off", "off");
    assert!(!String::from_utf8_lossy(&d.raw).contains("\x1b_G"), "no graphics commands");
    assert!(!d.text().contains('\u{10EEEE}'));
    let result = last_tool_result(env.requests().last().unwrap());
    assert!(result.contains("not sent to the model") && !result.contains("shown to the user"), "{result}");
    d.kill();
}
