//! The background task between the TUI and its hub: it asks for the peers
//! once a second (and for the attached peer's session or wake lane), carries out what a
//! human decided, and reports back as [`Msg`]s.
//!
//! The design choice: it is spawned after the first frame and talks to the
//! UI only through a channel, so a slow or missing hub never holds a draw.

use super::types::{Act, Msg, PeerHub, PeerRow, Watched};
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
                let is_model = matches!(act, Act::Model { .. });
                let said = said(&act);
                let res = hub.act(act).await.map(|()| said);
                if tx.send(Msg::Done { show_focused: is_model || res.is_err(), res }).is_err() {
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
        Act::Prompt { id, session: Some(s), text } => format!("sent to {id} ({s}): {text}"),
        Act::Prompt { id, session: None, text } => format!("sent to {id}: {text}"),
        Act::Cancel { id, session: Some(s) } => format!("cancelled {id} ({s})"),
        Act::Cancel { id, session: None } => format!("cancelled {id}"),
        Act::Model { id, model: Some(m) } => format!("{id}'s model calls now go to {m} (hub override)"),
        Act::Model { id, model: None } => format!("{id} uses the model it asks for"),
        Act::Answer { id, title, option, .. } => format!("{id}: answered {option:?} to {title}"),
    }
}
