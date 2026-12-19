//! The background task between the TUI and its hub: it asks for the peers
//! once a second (and for the attached peer's session or wake lane), carries out what a
//! human decided, and reports back as [`Msg`]s.
//!
//! The design choice: it is spawned after the first frame and talks to the
//! UI only through a channel, so a slow or missing hub never holds a draw.

use super::types::{Act, Msg, PeerHub, PeerRow, SecretAct, Watched};
use construct_core::permission::SecretReply;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};

/// How often the tile is refreshed while idle.
const EVERY: Duration = Duration::from_secs(1);
/// Faster refresh while watching a working peer so streaming feels live.
const FAST: Duration = Duration::from_millis(200);

pub(super) async fn run(
    hub: Arc<dyn PeerHub>,
    mut acts: mpsc::UnboundedReceiver<Act>,
    mut secrets: mpsc::UnboundedReceiver<SecretAct>,
    mut attached: watch::Receiver<Watched>,
    tx: mpsc::UnboundedSender<Msg>,
) {
    let mut cursor: Option<(String, Option<String>, u64, u64)> = None;
    let mut fast = false;
    loop {
        let wait = if fast { FAST } else { EVERY };
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            Ok(()) = attached.changed() => {}
            act = acts.recv() => {
                let Some(act) = act else { return };
                // A model switch or a fresh session changes what the focused
                // view shows: mirror the confirmation into it (#514, #540).
                let show_focused = matches!(act, Act::Model { .. } | Act::New { .. });
                let said = said(&act);
                let res = hub.act(act).await.map(|()| said);
                if tx.send(Msg::Done { show_focused: show_focused || res.is_err(), res }).is_err() {
                    return;
                }
            }
            Some(act) = secrets.recv() => {
                let said = match &act.input {
                    SecretReply::Secret(_) => format!("{}: sudo password sent", act.id),
                    SecretReply::Denied => format!("{}: sudo denied", act.id),
                    SecretReply::Cancelled => format!("{}: sudo cancelled", act.id),
                    SecretReply::Unsupported => format!("{}: sudo unavailable", act.id),
                };
                let res = hub.secret(&act.id, act.request, act.input).await.map(|()| said);
                if tx.send(Msg::Done { show_focused: res.is_err(), res }).is_err() {
                    return;
                }
            }
        }
        let (view, rows) = hub.snapshot().await;
        let reachable = view.state.control_reachable();
        let watching = attached.borrow_and_update().clone();
        fast = reachable && is_working(&rows, watching.as_ref());
        if tx.send(Msg::Hub(view, rows)).is_err() {
            return;
        }
        if let Some((id, lane)) = watching {
            if reachable {
                let cur = cursor
                    .as_ref()
                    .filter(|(cid, clane, _, _)| cid == &id && clane == &lane)
                    .map(|(_, _, e, s)| (*e, *s));
                let session = hub.session(&id, lane.as_deref(), cur).await;
                if let Ok(ref s) = session {
                    cursor = Some((id.clone(), lane.clone(), s.epoch, s.seq));
                    if s.prompt.is_some() || s.state.as_deref() == Some("working") {
                        fast = true;
                    }
                }
                if tx.send(Msg::Session(id, lane, Box::new(session))).is_err() {
                    return;
                }
            } else {
                // Keep the cached view and its cursor; the next live poll
                // resumes incrementally from where it stopped.
                fast = false;
            }
        } else {
            cursor = None;
        }
    }
}

fn is_working(rows: &[PeerRow], watching: Option<&(String, Option<String>)>) -> bool {
    let Some((id, lane)) = watching else { return false };
    let Some(row) = rows.iter().find(|r| &r.id == id) else { return false };
    match lane {
        None => row.working,
        Some(sid) => row.lanes.iter().any(|l| &l.session == sid && l.state == "working"),
    }
}

/// The transcript's line for an act that went through.
fn said(act: &Act) -> String {
    match act {
        Act::StartHub => "starting the hub".into(),
        Act::Approve(id) => format!("{id} approved: its key is pinned"),
        Act::Deny(id) => format!("{id}'s join denied"),
        Act::Prompt { id, session: Some(s), text } => one_line(&format!("sent to {id} ({s}): {text}")),
        Act::Prompt { id, session: None, text } => one_line(&format!("sent to {id}: {text}")),
        Act::Cancel { id, session: Some(s) } => format!("cancelled {id} ({s})"),
        Act::Cancel { id, session: None } => format!("cancelled {id}"),
        Act::New { id } => format!("{id} starts a fresh session"),
        Act::Model { id, model: Some(m) } => format!("{id}'s model calls now go to {m} (hub override)"),
        Act::Model { id, model: None } => format!("{id} uses the model it asks for"),
        Act::Answer { id, title, option, .. } => one_line(&format!("{id}: answered {option:?} to {title}")),
    }
}

/// How wide a notice's own text may get (#518).
const MAX_LINE: usize = 72;

/// One crisp line (#518): the first line only, cut to [`MAX_LINE`] chars with
/// an ellipsis, so a long prompt or permission title never floods the hub
/// transcript with a block of text.
fn one_line(text: &str) -> String {
    let first = text.lines().next().unwrap_or("");
    if first.chars().count() <= MAX_LINE {
        return first.to_string();
    }
    let head: String = first.chars().take(MAX_LINE - 1).collect();
    format!("{head}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_prompt_or_title_stays_one_crisp_line() {
        let act = Act::Prompt { id: "pi".into(), session: None, text: "x".repeat(200) };
        let sent = said(&act);
        assert_eq!(sent.chars().count(), MAX_LINE);
        assert!(sent.starts_with("sent to pi: "));
        assert!(sent.ends_with('…'));
        let act = Act::Answer { id: "pi".into(), question: 1, title: "cargo build".repeat(20), option: "once".into() };
        let answer = said(&act);
        assert_eq!(answer.chars().count(), MAX_LINE);
        assert!(answer.starts_with("pi: answered \"once\" to cargo build"));
        assert!(answer.ends_with('…'));
    }

    #[test]
    fn a_notice_keeps_only_its_first_line() {
        let act = Act::Prompt { id: "pi".into(), session: Some("w1".into()), text: "first line\nsecond line".into() };
        assert_eq!(said(&act), "sent to pi (w1): first line");
        let act = Act::Prompt { id: "pi".into(), session: None, text: "read\nand then write".into() };
        assert_eq!(said(&act), "sent to pi: read");
    }

    #[test]
    fn a_short_notice_is_untouched() {
        let act = Act::Answer { id: "pi".into(), question: 1, title: "read Cargo.toml".into(), option: "once".into() };
        assert_eq!(said(&act), "pi: answered \"once\" to read Cargo.toml");
        let act = Act::Prompt { id: "pi".into(), session: None, text: "y".repeat(MAX_LINE - "sent to pi: ".len()) };
        let said = said(&act);
        assert_eq!(said.chars().count(), MAX_LINE);
        assert!(!said.ends_with('…'), "exactly at the width keeps no ellipsis");
    }
}
