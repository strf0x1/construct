//! Peers in the TUI (#365, ADR 0074): the tile in the upper right, the popup
//! that approves a join or answers a peer's permission question, `/peer`, and
//! the attach view of a peer's session or one of its wake lanes (#418). A
//! lane whose turn failed is said once in the transcript; one asking a
//! question comes up in the popup like any other; routine lanes stay quiet.
//!
//! The TUI never names the hub crate (ADR 0069): the binary hands it a
//! [`PeerHub`], which speaks the hub's control socket, and a background task
//! polls it once a second, after the first frame. No hub, no tile. The one
//! design choice: a peer's question is answered only by a key pressed in the
//! peer popup. Nothing on the agent's side holds a `PeerHub`, so the
//! coordinator's model can never approve anything on a peer.

mod attach;
mod lanes;
mod panel;
mod poll;
mod tile;
mod types;

use crate::theme;
use attach::{Attach, AttachDrawn, AttachKey};
use crossterm::event::KeyEvent;
use panel::{Popup, PopupDrawn, PopupKey};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Color;
use std::collections::HashSet;
use std::sync::Arc;
use tile::TileRow;
use tokio::sync::{mpsc, watch};
use types::{Watched, now};

pub(crate) use tile::Tile;
pub use types::{Act, Lane, PeerHub, PeerRow, Question, Standing};
pub(crate) use types::{Decision, Msg};

/// Where everything peer-related landed this frame, for `motion`.
pub(crate) struct Drawn {
    pub(crate) tile: Option<(Rect, Vec<TileRow>)>,
    pub(crate) popup: Option<PopupDrawn>,
    pub(crate) decision: Option<Decision>,
    pub(crate) attach: Option<AttachDrawn>,
}

/// The TUI's peer state: coordinates the tile, popup, attach view and hub poller.
#[derive(Default)]
pub(crate) struct Peers {
    rows: Vec<PeerRow>,
    acts: Option<mpsc::UnboundedSender<Act>>,
    /// The peer, and the lane (`None`: interactive), the attach view shows.
    watching: Option<watch::Sender<Watched>>,
    attach: Option<Attach>,
    popup: Popup,
    /// `(peer, lane)` whose failed turn the transcript has already been told.
    told: HashSet<(String, String)>,
}

impl Peers {
    /// Poll `hub` from now on; messages arrive on `tx`.
    pub(crate) fn start(&mut self, hub: Arc<dyn PeerHub>, tx: mpsc::UnboundedSender<Msg>) {
        let (acts, rx) = mpsc::unbounded_channel();
        let (watching, attached) = watch::channel(None);
        tokio::spawn(poll::run(hub, rx, attached, tx));
        (self.acts, self.watching) = (Some(acts), Some(watching));
    }

    /// The popup is up (it breathes, and its key guard runs out).
    pub(crate) fn asking(&self) -> bool {
        self.popup.asking()
    }

    /// Fold in one message from the poller; what to say about it, if anything.
    pub(crate) fn on(&mut self, msg: Msg) -> Option<(Color, String)> {
        match msg {
            Msg::Peers(rows) => {
                self.rows = rows.unwrap_or_default();
                self.popup.sync(&self.rows);
                lanes::failed(&self.rows, &mut self.told).map(|said| (theme::RED, said))
            }
            Msg::Done(Ok(said)) => Some((theme::CYAN, format!("⇄ {said}"))),
            Msg::Done(Err(why)) => {
                self.popup.clear_set_aside();
                Some((theme::RED, format!("⇄ {why}")))
            }
            Msg::Session(id, lane, text) => {
                if let Some(a) = self.attach.as_mut().filter(|a| a.id() == id && a.lane() == lane.as_deref()) {
                    a.set_text(text.unwrap_or_else(|e| format!("session unavailable: {e}")));
                }
                None
            }
        }
    }

    /// Handle a key for the peer popup or the attach view; true when used here.
    pub(crate) fn key(&mut self, k: KeyEvent) -> bool {
        match self.popup.key(&self.rows, k) {
            PopupKey::Consumed => return true,
            PopupKey::Send(act) => {
                self.send(act);
                return true;
            }
            PopupKey::Inactive => {}
        }
        let Some(a) = self.attach.as_ref() else {
            return false;
        };
        let lanes = self.row(a.id()).is_some_and(|r| !r.lanes.is_empty());
        let Some(a) = self.attach.as_mut() else {
            return false;
        };
        match a.key(k, lanes) {
            AttachKey::Close => {
                self.detach();
                true
            }
            AttachKey::Lane(forward) => {
                self.step(forward);
                true
            }
            AttachKey::Consumed => true,
            AttachKey::Ignored => false,
        }
    }

    /// `/peer`, `/peer <name>`, `/peer <name> <prompt>`,
    /// `/peer <name> --model [<selector> | --clear]`,
    /// `/peer <name> --lane [<session>]`; what to say about it.
    pub(crate) fn command(&mut self, arg: &str) -> Option<(Color, String)> {
        let (id, text) = arg.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((arg, ""));
        if self.acts.is_none() {
            return Some((theme::DIM, "no peers: this build has no hub".into()));
        }
        if id.is_empty() {
            let list = tile::lines(&self.rows, now());
            if list.is_empty() {
                let none = "no peers yet (is `construct hub` running? `construct hub invite <id>` adds one)";
                return Some((theme::DIM, none.into()));
            }
            let rows: Vec<String> = list.iter().map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect()).collect();
            let how = "/peer <name> watches one · /peer <name> <prompt> sends · /peer <name> --model <model> switches · /peer <name> --lane lists its wake lanes";
            return Some((theme::DIM, format!("peers:\n{}\n{how}", rows.join("\n"))));
        }
        let Some(row) = self.row(id) else {
            return Some((theme::YELLOW, format!("no peer {id} — /peer lists them")));
        };
        if let Some(rest) = text.strip_prefix("--model").filter(|r| r.is_empty() || r.starts_with(' ')) {
            return self.model_command(id, rest.trim());
        }
        if let Some(rest) = text.strip_prefix("--lane").filter(|r| r.is_empty() || r.starts_with(' ')) {
            return self.lane_command(id, rest.trim());
        }
        if text.is_empty() {
            // Whatever it is waiting on comes back to the popup.
            self.popup.unhide_peer(id);
            self.attach(id, None);
            return None;
        }
        if row.standing != Standing::Pinned {
            let state = Tile::of(row, now()).word();
            return Some((theme::YELLOW, format!("{id} is {state}: only a joined peer takes prompts")));
        }
        self.send(Act::Prompt { id: id.to_string(), text: text.to_string() });
        None
    }

    /// Draw everything peer-related over `area` (the transcript's rows): the
    /// attach view, the tile, then the popup when `popup` (no local question is
    /// on screen, which takes the keys first).
    pub(crate) fn draw(&mut self, f: &mut Frame, area: Rect, popup: bool, phase: f32) -> Drawn {
        let now = now();
        let attach = self.attach.as_mut().map(|a| {
            let row = self.rows.iter().find(|r| r.id == a.id());
            let lanes = row.map_or(&[][..], |r| &r.lanes[..]);
            a.render(f, area, row.map(|r| Tile::of(r, now)), lanes)
        });
        let tile = tile::render(f, area, &self.rows, now);
        let (popup_drawn, decision) = self.popup.draw(f, area, &self.rows, popup, phase, now);
        Drawn { tile, popup: popup_drawn, decision, attach }
    }

    fn send(&self, act: Act) {
        if let Some(tx) = &self.acts {
            let _ = tx.send(act);
        }
    }

    fn row(&self, id: &str) -> Option<&PeerRow> {
        self.rows.iter().find(|r| r.id == id)
    }

    fn attach(&mut self, id: &str, lane: Option<String>) {
        self.attach = Some(Attach::new(id.to_string(), lane.clone()));
        if let Some(w) = &self.watching {
            w.send_replace(Some((id.to_string(), lane)));
        }
    }

    /// Show the next (or previous) of the attached peer's sessions.
    fn step(&mut self, forward: bool) {
        let Some(a) = &self.attach else { return };
        let Some(row) = self.row(a.id()) else { return };
        let (id, next) = (a.id().to_string(), lanes::step(row, a.lane(), forward));
        self.attach(&id, next);
    }

    fn detach(&mut self) {
        self.attach = None;
        if let Some(w) = &self.watching {
            w.send_replace(None);
        }
    }

    fn lane_command(&mut self, id: &str, arg: &str) -> Option<(Color, String)> {
        let row = self.row(id)?;
        if arg.is_empty() {
            return Some((theme::DIM, lanes::list(row)));
        }
        match lanes::find(row, arg) {
            Ok(lane) => {
                self.popup.unhide_peer(id);
                self.attach(id, Some(lane));
                None
            }
            Err(why) => Some((theme::YELLOW, why)),
        }
    }

    fn model_command(&self, id: &str, arg: &str) -> Option<(Color, String)> {
        let row = self.row(id)?;
        match arg {
            "" => {
                let shown = match &row.model {
                    Some((m, true)) => format!("{id}: {m}, set at the hub · /peer {id} --model --clear goes back"),
                    Some((m, false)) => format!("{id}: {m}, its own"),
                    None => format!("{id}: its own model (no model call through the hub yet)"),
                };
                Some((theme::DIM, shown))
            }
            _ if row.standing == Standing::Revoked => Some((theme::YELLOW, format!("{id} is revoked"))),
            "--clear" => {
                self.send(Act::Model { id: id.to_string(), model: None });
                None
            }
            m => {
                self.send(Act::Model { id: id.to_string(), model: Some(m.to_string()) });
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::types::test_row;
    use super::*;

    fn lane(sid: &str, attention: Option<&str>) -> Lane {
        Lane {
            session: sid.into(),
            state: "idle".into(),
            turn: 1,
            stop: None,
            attention: attention.map(str::to_string),
        }
    }

    fn peers(lanes: Vec<Lane>) -> (Peers, watch::Receiver<Watched>) {
        let (tx, rx) = watch::channel(None);
        let (acts, _) = mpsc::unbounded_channel();
        let mut p = Peers { watching: Some(tx), acts: Some(acts), ..Peers::default() };
        p.rows = vec![PeerRow { lanes, ..test_row("pi", Standing::Pinned) }];
        (p, rx)
    }

    #[test]
    fn tab_steps_from_the_interactive_session_through_each_lane_and_back() {
        let (mut p, rx) = peers(vec![lane("w1", None), lane("w2", None)]);
        assert_eq!(p.command("pi"), None);
        let seen = |rx: &watch::Receiver<Watched>| rx.borrow().clone().and_then(|(_, l)| l);
        let tab = KeyEvent::from(crossterm::event::KeyCode::Tab);
        assert!(p.key(tab));
        assert_eq!(seen(&rx).as_deref(), Some("w1"), "the poller asks for the lane");
        assert!(p.key(tab));
        assert_eq!(seen(&rx).as_deref(), Some("w2"));
        assert!(p.key(tab));
        assert_eq!(seen(&rx), None, "round to the interactive session");
        assert!(p.key(KeyEvent::from(crossterm::event::KeyCode::BackTab)));
        assert_eq!(seen(&rx).as_deref(), Some("w2"));
        // A session's text lands only on the view showing that session.
        p.on(Msg::Session("pi".into(), Some("w1".into()), Ok("not shown".into())));
        p.on(Msg::Session("pi".into(), Some("w2".into()), Ok("lane two".into())));
        assert_eq!(p.attach.as_ref().map(|a| a.lane()), Some(Some("w2")));
    }

    #[test]
    fn tab_is_the_composers_when_the_peer_has_no_lanes() {
        let (mut p, _rx) = peers(vec![]);
        p.command("pi");
        assert!(!p.key(KeyEvent::from(crossterm::event::KeyCode::Tab)));
    }

    #[test]
    fn lane_opens_by_part_of_its_id_and_says_when_it_is_unknown_or_ambiguous() {
        let (mut p, rx) = peers(vec![lane("20261128-1-ab12", None), lane("20261128-2-cd34", None)]);
        assert!(p.command("pi --lane").unwrap().1.contains("20261128-2-cd34  turn 1 idle"));
        assert!(p.command("pi --lane 20261128").unwrap().1.contains("matches 2"));
        assert!(p.command("pi --lane zz").unwrap().1.contains("no wake lane zz"));
        assert_eq!(p.command("pi --lane cd34"), None);
        assert_eq!(rx.borrow().clone(), Some(("pi".into(), Some("20261128-2-cd34".into()))));
    }

    #[test]
    fn a_failed_lane_is_told_once_and_again_only_after_it_clears() {
        let (mut p, _rx) = peers(vec![]);
        let rows = |a| vec![PeerRow { lanes: vec![lane("w1", a)], ..test_row("pi", Standing::Pinned) }];
        let (color, said) = p.on(Msg::Peers(Some(rows(Some("error"))))).unwrap();
        assert_eq!(color, theme::RED);
        assert_eq!(said, "⇄ pi: wake lane w1 ended in error · /peer pi --lane w1 opens it");
        assert_eq!(p.on(Msg::Peers(Some(rows(Some("error"))))), None, "said once");
        assert_eq!(p.on(Msg::Peers(Some(rows(Some("permission"))))), None, "a question goes to the popup");
        assert!(p.on(Msg::Peers(Some(rows(Some("error"))))).is_some(), "a new failure is said again");
    }
}
