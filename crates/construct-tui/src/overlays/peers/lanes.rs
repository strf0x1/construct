//! A peer's wake lanes in the TUI (#418): the order tab steps through a
//! peer's sessions, `/peer <name> --lane`, and the transcript line for a
//! lane whose turn failed.
//!
//! The design choice: only a failed turn is said in the transcript, once per
//! failure. A lane asking a question already comes up in the popup, and a
//! routine lane stays quiet, so a peer waking every minute adds nothing.

use super::types::{PeerRow, clean};
use std::collections::HashSet;

/// The session after (or before) `at` among `row`'s: its interactive one
/// (`None`), then each wake lane in the order the hub lists them.
pub(super) fn step(row: &PeerRow, at: Option<&str>, forward: bool) -> Option<String> {
    let ring: Vec<Option<&str>> = std::iter::once(None).chain(row.lanes.iter().map(|l| Some(&*l.session))).collect();
    let i = ring.iter().position(|s| *s == at).unwrap_or(0);
    let next = if forward { (i + 1) % ring.len() } else { (i + ring.len() - 1) % ring.len() };
    ring[next].map(str::to_string)
}

/// What `/peer <name> --lane` says.
pub(super) fn list(row: &PeerRow) -> String {
    let id = &row.id;
    if row.lanes.is_empty() {
        return format!("{id} has no wake lanes");
    }
    let lines: Vec<String> = row
        .lanes
        .iter()
        .map(|l| {
            let stop = l.stop.as_deref().map(|s| format!(" ({s})")).unwrap_or_default();
            let why = match l.attention.as_deref() {
                Some("permission") => "  ! waiting for permission",
                Some("error") => "  ! ended in error",
                _ => "",
            };
            clean(&format!("  {}  turn {} {}{stop}{why}", l.session, l.turn, l.state))
        })
        .collect();
    let how = format!("/peer {id} --lane <session> opens one · tab steps through them while watching");
    format!("{id}'s wake lanes:\n{}\n{how}", lines.join("\n"))
}

/// The one lane whose id contains `part`, or why there is not one.
pub(super) fn find(row: &PeerRow, part: &str) -> Result<String, String> {
    let id = &row.id;
    let hits: Vec<&str> = row.lanes.iter().map(|l| &*l.session).filter(|s| s.contains(part)).collect();
    match hits[..] {
        [one] => Ok(one.to_string()),
        [] => Err(format!("{id} has no wake lane {part} — /peer {id} --lane lists them")),
        _ => Err(format!("{part} matches {} of {id}'s lanes", hits.len())),
    }
}

/// One line for each lane whose turn failed since `told` was last updated;
/// `told` becomes the set failing now, so a lane that clears and fails
/// again is said again.
pub(super) fn failed(rows: &[PeerRow], told: &mut HashSet<(String, String)>) -> Option<String> {
    let now: HashSet<(String, String)> = rows
        .iter()
        .flat_map(|r| {
            r.lanes
                .iter()
                .filter(|l| l.attention.as_deref() == Some("error"))
                .map(|l| (r.id.clone(), l.session.clone()))
        })
        .collect();
    let mut new: Vec<&(String, String)> = now.difference(told).collect();
    new.sort();
    let said: Vec<String> = new
        .iter()
        .map(|(id, sid)| {
            let sid = clean(sid);
            format!("⇄ {id}: wake lane {sid} ended in error · /peer {id} --lane {sid} opens it")
        })
        .collect();
    *told = now;
    (!said.is_empty()).then(|| said.join("\n"))
}
