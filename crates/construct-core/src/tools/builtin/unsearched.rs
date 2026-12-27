//! What a search that found nothing says about the places it did not look.
//!
//! The design choice: an empty answer is the one a model acts on as a fact
//! ("it isn't in the repo"), so it carries its limits, while a search with
//! results stays as short as before. Secret files are named as a kind, never
//! counted: how many there are is not the model's to learn from a search.

use super::fs::display;
use crate::sandbox::Policy;
use crate::tools::{Ctx, ToolError};
use std::path::Path;

const REACH: &str = "To look in a hidden or ignored folder, pass it as path.";

/// Why grep read nothing in a file it opened, or could not open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Skip {
    Binary,
    Unreadable,
}

/// How a tree search spent its files.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Tally {
    pub searched: usize,
    pub binary: usize,
    pub unreadable: usize,
}

/// A place that isn't there is an error, not an empty result.
pub(super) fn must_exist(root: &Path) -> Result<(), ToolError> {
    if std::fs::metadata(root).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) {
        let msg = format!("{} does not exist, so nothing was searched", root.display());
        return Err(ToolError::new("not_found", msg));
    }
    Ok(())
}

/// grep's answer when no file under a directory matched.
pub(super) fn no_matches(policy: &Policy, tally: Tally, include: Option<&str>) -> String {
    let Tally { searched, binary, unreadable } = tally;
    let mut out = match (searched, include) {
        (0, Some(glob)) => format!("no matches: no text file fits include {glob}"),
        (0, None) => "no matches: there was no text file to search".into(),
        (1, _) => "no matches in the 1 file searched".into(),
        (n, _) => format!("no matches in the {n} files searched"),
    };
    out.push_str(&format!(". Not searched: {}", kinds(policy, false)));
    if binary > 0 {
        out.push_str(&format!(", {binary} binary"));
    }
    if unreadable > 0 {
        out.push_str(&format!(", {unreadable} unreadable"));
    }
    out.push_str(&format!(". {REACH}"));
    out
}

/// grep's answer when the one file it was pointed at gave nothing.
pub(super) fn no_matches_in(ctx: &Ctx, path: &Path, skip: Option<Skip>) -> String {
    let shown = display(ctx.cwd(), path);
    match skip {
        Some(Skip::Binary) => format!("not searched: {shown} is a binary file"),
        Some(Skip::Unreadable) => format!("not searched: {shown} can't be read"),
        None => "no matches".into(),
    }
}

/// glob's answer when nothing matched. `hidden` is whether it looked at
/// hidden files too.
pub(super) fn no_files(policy: &Policy, hidden: bool) -> String {
    format!("no files matched. Not listed: {}. {REACH}", kinds(policy, hidden))
}

/// The files the walk (`fs::walker`) leaves out. With the sandbox off there
/// is no secret-file list, so none are.
fn kinds(policy: &Policy, hidden: bool) -> &'static str {
    match (hidden, policy.off) {
        (false, false) => "hidden, gitignored and credential files",
        (false, true) => "hidden and gitignored files",
        (true, false) => "gitignored and credential files",
        (true, true) => "gitignored files",
    }
}
