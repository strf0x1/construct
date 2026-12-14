//! Peers in the TUI (#365, ADR 0074): the tile in the upper right, the popup
//! that approves a join or answers a peer's permission question, the `ctrl+g`
//! peer switcher, `/peer`, and the focused peer view of a peer's session or one
//! of its wake lanes (#418). A lane whose turn failed is said once in the
//! transcript; one asking a question comes up in the popup like any other;
//! routine lanes stay quiet.
//!
//! The TUI never names the hub crate (ADR 0069): the binary hands it a
//! [`PeerHub`], which speaks the hub's control socket, and a background task
//! polls it (fast while watching a working peer), after the first frame. No
//! hub, no tile. The one design choice: a peer's question is answered only by
//! a key pressed in the peer popup. Nothing on the agent's side holds a
//! `PeerHub`, so the coordinator's model can never approve anything on a peer.

mod attach;
mod command;
mod lanes;
mod panel;
mod poll;
mod sanitize;
mod switcher;
mod tile;
mod types;

use crate::theme;
use crate::transcript::Item;
use attach::{Attach, AttachDrawn, AttachKey};
use construct_core::tools::Catalog;
use crossterm::event::KeyEvent;
use panel::{Popup, PopupDrawn, PopupKey};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Color;
use std::collections::HashSet;
use std::sync::Arc;
use switcher::{SwitchPick, Switcher};
use tile::TileRow;
use tokio::sync::{mpsc, watch};
use types::{Watched, now};

pub(crate) use tile::Tile;
pub use types::{Act, Lane, PeerHub, PeerRow, PeerSession, Question, Standing};
pub(crate) use types::{AttachAction, Decision, Focused, ModelTarget, Msg};

/// Where everything peer-related landed this frame, for `motion`.
pub(crate) struct Drawn {
    pub(crate) tile: Option<(Rect, Vec<TileRow>)>,
    pub(crate) popup: Option<PopupDrawn>,
    pub(crate) decision: Option<Decision>,
    pub(crate) attach: Option<AttachDrawn>,
}

/// The TUI's peer state: coordinates the tile, popup, switcher, focused view
/// and hub poller.
#[derive(Default)]
pub(crate) struct Peers {
    rows: Vec<PeerRow>,
    acts: Option<mpsc::UnboundedSender<Act>>,
    /// The peer, and the lane (`None`: interactive), the focused view shows.
    watching: Option<watch::Sender<Watched>>,
    attach: Option<Attach>,
    switcher: Option<Switcher>,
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

    /// The popup is up or a focused peer is working (drives frame animation).
    pub(crate) fn animating(&self) -> bool {
        self.popup.asking() || self.focused().is_some_and(|f| f.working)
    }

    /// Currently focused peer session, if any.
    pub(crate) fn focused(&self) -> Option<Focused<'_>> {
        let a = self.attach.as_ref()?;
        let row = self.row(a.id());
        let state = row.map(|r| Tile::of(r, now()));
        let lanes = row.map_or(&[][..], |r| &r.lanes[..]);
        let (model, model_set) =
            row.and_then(|r| r.model.as_ref()).map_or((None, false), |(m, s)| (Some(m.as_str()), *s));
        let (started_at, last_at, activity) = a.progress();
        Some(Focused {
            id: a.id(),
            lane: a.lane(),
            working: a.is_working(state, lanes),
            started_at,
            last_at,
            activity,
            model,
            model_set,
            session: a.session_id(),
            scroll: a.scroll(),
            totals: a.totals(),
        })
    }

    /// Open the `ctrl+g` peer switcher modal.
    pub(crate) fn open_switcher(&mut self, local_session: &str, local_busy: bool) {
        let cur = self.attach.as_ref().map(|a| (a.id(), a.lane()));
        self.switcher = Some(Switcher::open(&self.rows, local_session, local_busy, cur));
    }

    /// Clear cached lines on resize.
    pub(crate) fn on_resize(&mut self) {
        if let Some(a) = self.attach.as_mut() {
            a.clear_cache();
        }
    }

    /// Return to local focus.
    pub(crate) fn detach(&mut self) {
        self.attach = None;
        if let Some(w) = &self.watching {
            w.send_replace(None);
        }
    }

    /// Send a prompt directly to the currently focused peer/lane.
    pub(crate) fn submit_focused(&self, text: String) -> Option<(Color, String)> {
        let a = self.attach.as_ref()?;
        let Some(row) = self.row(a.id()) else {
            return Some((theme::YELLOW, format!("{} is no longer listed by the hub", a.id())));
        };
        if row.standing != Standing::Pinned {
            let state = Tile::of(row, now()).word();
            return Some((theme::YELLOW, format!("{} is {state}: only a joined peer takes prompts", a.id())));
        }
        self.send(Act::Prompt { id: a.id().to_string(), session: a.lane().map(str::to_string), text });
        None
    }

    /// Cancel the turn running on the currently focused peer/lane.
    pub(crate) fn cancel_focused(&self) -> Option<(Color, String)> {
        let a = self.attach.as_ref()?;
        self.send(Act::Cancel { id: a.id().to_string(), session: a.lane().map(str::to_string) });
        Some((theme::YELLOW, format!("cancelling {} · press esc again to return to local", a.id())))
    }

    /// Append a local UI item (notice or listing) to the focused peer view.
    pub(crate) fn push_focused(&mut self, item: Item) {
        if let Some(a) = self.attach.as_mut() {
            a.push(item);
        }
    }

    /// Fold in one message from the poller; what to say about it, if anything.
    pub(crate) fn on(&mut self, msg: Msg, catalog: Option<&Catalog>) -> Option<(Color, String)> {
        match msg {
            Msg::Peers(rows) => {
                self.rows = rows.unwrap_or_default();
                self.popup.sync(&self.rows);
                lanes::failed(&self.rows, &mut self.told).map(|said| (theme::RED, said))
            }
            Msg::Done { show_focused, res } => {
                let (color, text) = match res {
                    Ok(said) => (theme::CYAN, format!("⇄ {said}")),
                    Err(why) => {
                        self.popup.clear_set_aside();
                        (theme::RED, format!("⇄ {why}"))
                    }
                };
                if show_focused && let Some(a) = self.attach.as_mut() {
                    a.push(Item::Notice(color, text.clone()));
                }
                Some((color, text))
            }
            Msg::Session(id, lane, res) => {
                if let Some(a) = self.attach.as_mut().filter(|a| a.id() == id && a.lane() == lane.as_deref()) {
                    a.apply(*res, catalog);
                }
                None
            }
        }
    }

    /// Handle a key for the peer join/permission popup; true when consumed.
    pub(crate) fn popup_key(&mut self, k: KeyEvent) -> bool {
        match self.popup.key(&self.rows, k) {
            PopupKey::Consumed => true,
            PopupKey::Send(act) => {
                self.send(act);
                true
            }
            PopupKey::Inactive => false,
        }
    }

    /// Handle a key for the `ctrl+g` peer switcher modal; true when open.
    pub(crate) fn switcher_key(&mut self, k: KeyEvent, local_session: &str, local_busy: bool) -> bool {
        let Some(mut sw) = self.switcher.take() else { return false };
        let cur = self.attach.as_ref().map(|a| (a.id(), a.lane()));
        match sw.key(k, &self.rows, local_session, local_busy, cur) {
            SwitchPick::Stay => self.switcher = Some(sw),
            SwitchPick::Close => {}
            SwitchPick::Local => self.detach(),
            SwitchPick::Peer { id, lane } => {
                self.popup.unhide_peer(&id);
                if self.row(&id).is_some_and(|r| r.standing != Standing::Pending) {
                    self.attach(&id, lane);
                }
            }
        }
        true
    }

    /// Handle a key for the focused peer view (when no modal/palette took it).
    pub(crate) fn attach_key(&mut self, k: KeyEvent, composer_empty: bool) -> AttachAction {
        let Some(a) = self.attach.as_ref() else { return AttachAction::Ignored };
        let row = self.row(a.id());
        let has_lanes = row.is_some_and(|r| !r.lanes.is_empty());
        let working = a.is_working(row.map(|r| Tile::of(r, now())), row.map_or(&[][..], |r| &r.lanes[..]));
        let Some(a) = self.attach.as_mut() else { return AttachAction::Ignored };
        match a.key(k, has_lanes, working, composer_empty) {
            AttachKey::Close => {
                self.detach();
                AttachAction::Consumed
            }
            AttachKey::Cancel => match self.cancel_focused() {
                Some((c, msg)) => AttachAction::Toast(c, msg),
                None => AttachAction::Consumed,
            },
            AttachKey::Lane(forward) => {
                self.step(forward);
                AttachAction::Consumed
            }
            AttachKey::Consumed => AttachAction::Consumed,
            AttachKey::Ignored => AttachAction::Ignored,
        }
    }

    /// Draw everything peer-related over `area` (the transcript's rows): the
    /// focused view, the tile, then the popup when `popup` (no local question is
    /// on screen, which takes the keys first).
    pub(crate) fn draw(&mut self, f: &mut Frame, area: Rect, popup: bool, phase: f32) -> Drawn {
        let at = now();
        let focused_id = self.attach.as_ref().map(|a| a.id().to_string());
        let attach = self.attach.as_mut().map(|a| {
            let row = self.rows.iter().find(|r| r.id == a.id());
            let lanes = row.map_or(&[][..], |r| &r.lanes[..]);
            a.render(f, area, row.map(|r| Tile::of(r, at)), lanes, phase)
        });
        let tile = tile::render(f, area, &self.rows, at, focused_id.as_deref());
        let (popup_drawn, decision) = self.popup.draw(f, area, &self.rows, popup, phase, at);
        Drawn { tile, popup: popup_drawn, decision, attach }
    }

    /// Draw the `ctrl+g` switcher modal over `modal_area`, if open.
    pub(crate) fn draw_switcher(&mut self, f: &mut Frame, modal_area: Rect, local_session: &str, local_busy: bool) {
        let cur = self.attach.as_ref().map(|a| (a.id().to_string(), a.lane().map(str::to_string)));
        if let Some(sw) = self.switcher.as_mut() {
            let focused = cur.as_ref().map(|(id, l)| (id.as_str(), l.as_deref()));
            sw.render(f, modal_area, &self.rows, local_session, local_busy, focused);
        }
    }

    pub(super) fn focused_id(&self) -> Option<&str> {
        self.attach.as_ref().map(Attach::id)
    }

    pub(super) fn send(&self, act: Act) {
        if let Some(tx) = &self.acts {
            let _ = tx.send(act);
        }
    }

    pub(super) fn row(&self, id: &str) -> Option<&PeerRow> {
        self.rows.iter().find(|r| r.id == id)
    }

    pub(super) fn unhide_and_attach(&mut self, id: &str, lane: Option<String>) {
        self.popup.unhide_peer(id);
        self.attach(id, lane);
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
        assert!(matches!(p.attach_key(tab, true), AttachAction::Consumed));
        assert_eq!(seen(&rx).as_deref(), Some("w1"), "the poller asks for the lane");
        assert!(matches!(p.attach_key(tab, true), AttachAction::Consumed));
        assert_eq!(seen(&rx).as_deref(), Some("w2"));
        assert!(matches!(p.attach_key(tab, true), AttachAction::Consumed));
        assert_eq!(seen(&rx), None, "round to the interactive session");
        assert!(matches!(
            p.attach_key(KeyEvent::from(crossterm::event::KeyCode::BackTab), true),
            AttachAction::Consumed
        ));
        assert_eq!(seen(&rx).as_deref(), Some("w2"));
    }

    #[test]
    fn tab_is_the_composers_when_the_peer_has_no_lanes() {
        let (mut p, _rx) = peers(vec![]);
        p.command("pi");
        assert!(matches!(p.attach_key(KeyEvent::from(crossterm::event::KeyCode::Tab), true), AttachAction::Ignored));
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
        let (color, said) = p.on(Msg::Peers(Some(rows(Some("error")))), None).unwrap();
        assert_eq!(color, theme::RED);
        assert_eq!(said, "⇄ pi: wake lane w1 ended in error · /peer pi --lane w1 opens it");
        assert_eq!(p.on(Msg::Peers(Some(rows(Some("error")))), None), None, "said once");
        assert_eq!(p.on(Msg::Peers(Some(rows(Some("permission")))), None), None, "a question goes to the popup");
        assert!(p.on(Msg::Peers(Some(rows(Some("error")))), None).is_some(), "a new failure is said again");
    }

    #[test]
    fn focused_model_respects_llm_mode_and_dispatches_act() {
        use construct_core::config::Llm;

        let (tx, _rx) = watch::channel(None);
        let (acts, mut got) = mpsc::unbounded_channel();
        let mut p = Peers { watching: Some(tx), acts: Some(acts), ..Peers::default() };
        p.rows = vec![
            PeerRow { llm_mode: Some(Llm::Hub), ..test_row("hub-pi", Standing::Pinned) },
            PeerRow { llm_mode: Some(Llm::Local), ..test_row("local-pi", Standing::Pinned) },
        ];

        // Hub peer: allowed and dispatches Act::Model.
        p.unhide_and_attach("hub-pi", None);
        assert!(p.focused_model_target().unwrap().is_ok());
        assert_eq!(p.set_model("hub-pi", Some("small".into())), None);
        assert_eq!(got.try_recv().unwrap(), Act::Model { id: "hub-pi".into(), model: Some("small".into()) });
        assert_eq!(p.set_model("hub-pi", None), None);
        assert_eq!(got.try_recv().unwrap(), Act::Model { id: "hub-pi".into(), model: None });

        // Local peer: warns and dispatches nothing.
        p.unhide_and_attach("local-pi", None);
        let (color, warn) = p.focused_model_target().unwrap().err().unwrap();
        assert_eq!(color, theme::YELLOW);
        assert!(warn.contains("llm = \"local\""), "{warn}");
        assert!(p.set_model("local-pi", Some("small".into())).is_some());
        assert!(p.set_model("local-pi", None).is_some());
        assert!(got.try_recv().is_err(), "no Act::Model for local peer");
    }
}
