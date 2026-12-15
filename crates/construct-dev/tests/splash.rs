//! The splash, as a user starting construct sees it: the launch's logo,
//! pinned by `CONSTRUCT_SPLASH` (ADR 0092), and a tagline that claims
//! "learns as it goes" until the home has learned something, then shows
//! what. The harness pins `classic` for every other test; these name
//! another, or a name that is no logo.

use crate::common::*;
use construct_dev::drive;
use serde_json::json;

/// The screen once the splash is up, motion off, with `CONSTRUCT_SPLASH=pick`.
fn splash_with(name: &str, pick: &str) -> String {
    splash_in(&Env::new(name, json!({ "steps": [{ "text": "never asked" }] })), pick, "enter send")
}

/// The screen of a launch in `env` once `shows` is on it.
fn splash_in(env: &Env, pick: &str, shows: &str) -> String {
    let mut vars: Vec<(String, String)> = env.env().into_iter().filter(|(k, _)| k != "CONSTRUCT_SPLASH").collect();
    vars.push(("CONSTRUCT_SPLASH".into(), pick.into()));
    let mut d =
        drive::Driver::spawn(&[construct().display().to_string()], &vars, Some(env.work.to_str().unwrap()), 100, 30)
            .unwrap();
    let mut log = Vec::new();
    let script = format!("wait \"{shows}\" {}\n", budget(3000));
    if let Err(e) = drive::run_script(&mut d, &script, &mut log) {
        panic!("{e:#}\n{}", String::from_utf8_lossy(&log));
    }
    let text = d.text();
    d.kill();
    text
}

const CLASSIC: &str = "┏━━ ┏━┓ ┏┓┃ ┏━━ ━┳━ ┏━┓ ┃ ┃ ┏━━ ━┳━";
const KEYSTONE: &str = "▄▀▀▀▀ ▄▀▀▀▄ █▄  █ ▄▀▀▀▀ ▀▀█▀▀ █▀▀▀▄ █   █ ▄▀▀▀▀ ▀▀█▀▀";
const ASSEMBLY: &str = "⣴⠟⠛⠛⠛ ⣴⠟⠛⠻⣦ ⣿⣦⡀ ⣿ ⣴⠛⠛⠛⠛ ⠛⠻⣿⠟⠛ ⣾⠟⠛⠻⣦ ⣿   ⣿ ⣴⠟⠛⠛⠛ ⠛⠻⣿⠟⠛";

#[test]
fn a_pinned_logo_is_the_one_drawn() {
    let screen = splash_with("splash_pinned", "keystone");
    assert!(screen.contains(KEYSTONE), "keystone's wordmark\n{screen}");
    assert!(!screen.contains(CLASSIC), "not the classic one\n{screen}");
    assert!(screen.contains("lean · fast · learns as it goes"), "the rest of the splash is there\n{screen}");
    let cube = splash_with("splash_cube", "cube");
    let lockup = cube.lines().find(|l| l.contains(KEYSTONE)).unwrap_or_default();
    assert!(
        lockup.trim_start().starts_with(|c| ('\u{2800}'..='\u{28ff}').contains(&c)),
        "the cube beside the wordmark\n{cube}"
    );
}

#[test]
fn a_name_that_is_no_logo_still_draws_one() {
    let screen = splash_with("splash_unknown", "nope");
    let drawn = [CLASSIC, KEYSTONE, ASSEMBLY].iter().filter(|l| screen.contains(*l)).count();
    assert_eq!(drawn, 1, "exactly one logo\n{screen}");
}

#[test]
fn the_tagline_shows_what_was_learned_once_there_is_something() {
    let skill_md = "---\nname: release-notes\ndescription: Writing release notes from the changelog\n---\n\n1. Read CHANGELOG.md\n";
    let env = Env::new(
        "splash_learned",
        json!({ "steps": [
            { "call": "memory", "args": { "target": "user", "operations": [
                { "action": "add", "content": "Likes short answers" },
                { "action": "add", "content": "Releases on Fridays" }
            ] } },
            { "call": "skill_manage", "args": { "action": "create", "name": "release-notes", "content": skill_md } },
            { "text": "noted" }
        ] }),
    );
    let out = env.run(&["run", "--no-learn", "remember how I release"]);
    assert!(out.status.success(), "{}", text(&out));
    let learned = "◆ 1 skill learned · 2 things remembered · new: release-notes";
    let screen = splash_in(&env, "classic", "release-notes");
    assert!(screen.contains(learned), "what was learned, counted\n{screen}");
    assert!(!screen.contains("learns as it goes"), "instead of the claim\n{screen}");
    assert!(!screen.contains("Fridays"), "a memory's text stays off the splash\n{screen}");
}
