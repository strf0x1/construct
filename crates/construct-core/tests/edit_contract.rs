//! Contract: `edit` finds the text the model meant, tolerating the ways a
//! model's copy of a file drifts from the file, and refuses to guess.

use construct_core::tools::edit::replace::replace_once;

#[test]
fn tiers() {
    // exact
    assert_eq!(replace_once("a b c", "b", "x", false).unwrap(), "a x c");
    // typographic quotes in the file, plain in the model's text
    assert_eq!(replace_once("say \u{201C}hi\u{201D}\n", "say \"hi\"", "bye", false).unwrap(), "bye\n");
    // trailing whitespace differs
    assert_eq!(replace_once("fn a() {   \n}\n", "fn a() {\n}", "x", false).unwrap(), "x\n");
    // CRLF preserved
    assert_eq!(replace_once("a\r\nb\r\n", "a\nb", "c\nd", false).unwrap(), "c\r\nd\r\n");
    // ambiguity is an error unless replace_all
    assert!(replace_once("x x", "x", "y", false).is_err());
    assert_eq!(replace_once("x x", "x", "y", true).unwrap(), "y y");
}

use construct_core::tools::edit::replace::{EditSpec, replace_batch};

#[test]
fn batch_applies_disjoint_edits_against_the_original() {
    let text = "a\nb\nc\nd\n";
    let edits = [EditSpec { old: "a", new: "A", all: false }, EditSpec { old: "c", new: "C", all: false }];
    assert_eq!(replace_batch(text, &edits).unwrap(), "A\nb\nC\nd\n");
}

#[test]
fn batch_rejects_overlapping_edits_and_writes_nothing() {
    let text = "x x x";
    let edits = [EditSpec { old: "x x", new: "y", all: false }, EditSpec { old: "x x", new: "z", all: false }];
    assert!(replace_batch(text, &edits).is_err());
}

#[test]
fn batch_failure_aborts_the_whole_call() {
    let text = "a b c";
    let edits = [EditSpec { old: "a", new: "A", all: false }, EditSpec { old: "missing", new: "B", all: false }];
    assert!(replace_batch(text, &edits).is_err());
}

#[test]
fn batch_replace_all_is_per_edit() {
    let text = "x y x";
    let edits = [EditSpec { old: "x", new: "X", all: true }];
    assert_eq!(replace_batch(text, &edits).unwrap(), "X y X");
    let edits = [EditSpec { old: "x", new: "X", all: false }];
    assert!(replace_batch(text, &edits).is_err());
}

#[test]
fn bom_is_stripped_for_matching_and_restored_byte_for_byte() {
    let text = "\u{feff}line one\nline two\n";
    assert_eq!(replace_once(text, "line one", "first", false).unwrap(), "\u{feff}first\nline two\n");
    assert_eq!(replace_once(text, "line two", "last", false).unwrap(), "\u{feff}line one\nlast\n");
    // no BOM added to a file that had none
    assert_eq!(replace_once("line one\n", "line one", "first", false).unwrap(), "first\n");
}

#[test]
fn diff_summary_fails_on_an_empty_diff() {
    use construct_core::tools::edit::diff_summary;
    assert!(diff_summary("", "").is_err());
    assert!(diff_summary("a\n", "a\n").is_err());
    assert!(diff_summary("a\n", "b\n").is_ok());
}
