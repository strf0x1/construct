//! Focused peer view: renders a peer's interactive session or wake lane using
//! the TUI's real [`Transcript`] inside a cyan-bordered frame, so markdown,
//! collapsible tools, diffs, reasoning, `ctrl+o` expansion, scrolling, direct
//! prompting and `esc` cancel/return all work like a local session.
//!
//! The design choice: keeping the cyan rounded border and [`AttachDrawn`]
//! geometry lets `motion::peers` keep its tune-in beam, working border comet,
//! top-edge scroll fade and tune-out ghost while the composer beneath shifts
//! its target directly to the focused peer.

use super::sanitize;
use super::tile::Tile;
use super::types::{Lane, PeerSession, clean};
use crate::motion::Motion;
use crate::theme;
use crate::transcript::{Item, Scroll, Transcript};
use construct_core::journal::Totals;
use construct_core::tools::Catalog;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph};
use std::time::{Duration, Instant};

/// How long after `esc` cancels a working peer a second `esc` returns to local.
const CANCEL_EXIT_WINDOW: Duration = Duration::from_secs(3);

/// The peer attach view as drawn this frame, for `motion`.
pub(crate) struct AttachDrawn {
    pub(crate) area: Rect,
    pub(crate) inner: Rect,
    pub(crate) id: String,
    pub(crate) top: usize,
    pub(crate) text_len: usize,
    pub(crate) working: bool,
}

/// What a key did to the focused peer view.
pub(super) enum AttachKey {
    Close,
    Cancel,
    /// Step to the next session (true) or the previous one.
    Lane(bool),
    Consumed,
    Ignored,
}

/// The focused peer view: one peer's session, kept live by incremental deltas.
#[derive(Default)]
pub(super) struct Attach {
    id: String,
    lane: Option<String>,
    transcript: Transcript,
    totals: Totals,
    /// Last metadata snapshot from the hub (`events` drained).
    meta: Option<PeerSession>,
    err: Option<String>,
    seen_events: usize,
    cancel_armed: Option<Instant>,
    /// Local UI notices/boxes pushed before the first session snapshot arrived.
    pending: Vec<Item>,
}

impl Attach {
    pub(super) fn new(id: String, lane: Option<String>) -> Self {
        Self { id, lane, ..Self::default() }
    }

    pub(super) fn push(&mut self, item: Item) {
        if self.meta.is_some() {
            self.transcript.push(item);
            self.transcript.scroll_by(Scroll::Bottom);
        } else {
            self.pending.push(item);
        }
    }

    pub(super) fn id(&self) -> &str {
        &self.id
    }

    pub(super) fn lane(&self) -> Option<&str> {
        self.lane.as_deref()
    }

    pub(super) fn totals(&self) -> &Totals {
        &self.totals
    }

    pub(super) fn scroll(&self) -> usize {
        self.transcript.scroll()
    }

    pub(super) fn session_id(&self) -> Option<&str> {
        self.lane.as_deref().or_else(|| self.meta.as_ref().and_then(|m| m.session.as_deref()))
    }

    pub(super) fn progress(&self) -> (Option<u64>, Option<u64>, Option<&str>) {
        self.meta.as_ref().map_or((None, None, None), |m| (m.started_at, m.last_at, m.activity.as_deref()))
    }

    pub(super) fn clear_cache(&mut self) {
        self.transcript.clear_cache();
    }

    pub(super) fn apply(&mut self, res: Result<PeerSession, String>, catalog: Option<&Catalog>) {
        match res {
            Err(e) => self.err = Some(e),
            Ok(mut s) => {
                self.err = None;
                if s.full {
                    self.transcript = Transcript::default();
                    self.totals = Totals::default();
                    self.seen_events = 0;
                }
                for ev in std::mem::take(&mut s.events) {
                    sanitize::apply(&mut self.transcript, &mut self.totals, ev, catalog);
                    self.seen_events += 1;
                }
                self.meta = Some(s);
                if !self.pending.is_empty() {
                    for item in self.pending.drain(..) {
                        self.transcript.push(item);
                    }
                    self.transcript.scroll_by(Scroll::Bottom);
                }
            }
        }
    }

    /// Whether the session currently focused on screen is running a turn.
    pub(super) fn is_working(&self, state: Option<Tile>, lanes: &[Lane]) -> bool {
        if self.meta.as_ref().is_some_and(|m| m.prompt.is_some() || m.state.as_deref() == Some("working")) {
            return true;
        }
        match &self.lane {
            None => state == Some(Tile::Working),
            Some(sid) => lanes.iter().any(|l| &l.session == sid && l.state == "working"),
        }
    }

    /// Handle keys while focused on a peer: `esc` cancels if working (second
    /// `esc` returns to local) or closes when idle; `tab`/`shift-tab` cycles
    /// lanes when the composer is empty; `ctrl+o` expands tool outputs; arrow
    /// and page keys scroll the peer's transcript.
    pub(super) fn key(&mut self, k: KeyEvent, lanes: bool, working: bool, composer_empty: bool) -> AttachKey {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Esc => {
                if working && self.cancel_armed.is_none_or(|t| t.elapsed() >= CANCEL_EXIT_WINDOW) {
                    self.cancel_armed = Some(Instant::now());
                    AttachKey::Cancel
                } else {
                    self.cancel_armed = None;
                    AttachKey::Close
                }
            }
            KeyCode::Tab if lanes && composer_empty => AttachKey::Lane(true),
            KeyCode::BackTab if lanes && composer_empty => AttachKey::Lane(false),
            KeyCode::Char('o') if ctrl || k.modifiers.contains(KeyModifiers::ALT) => {
                self.transcript.toggle_expand();
                AttachKey::Consumed
            }
            KeyCode::Char('l') if ctrl => {
                self.transcript.clear_cache();
                AttachKey::Consumed
            }
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => {
                let s = match k.code {
                    KeyCode::Up => Scroll::Up(3),
                    KeyCode::Down => Scroll::Down(3),
                    KeyCode::PageUp => Scroll::Up(10),
                    _ => Scroll::Down(10),
                };
                self.transcript.scroll_by(s);
                AttachKey::Consumed
            }
            _ => AttachKey::Ignored,
        }
    }

    /// Draw the focused peer view over `area` (the transcript's rows).
    pub(super) fn render(
        &mut self,
        f: &mut Frame,
        area: Rect,
        state: Option<Tile>,
        lanes: &[Lane],
        phase: f32,
    ) -> AttachDrawn {
        let (title, mut working) = self.title(state, lanes);
        working |= self.is_working(state, lanes);
        let esc = if working { "esc cancel" } else { "esc close" };
        let tab = if lanes.is_empty() { "" } else { " · tab next session" };
        let hint = format!(" {esc}{tab} · ctrl+o expand · ctrl+g switch ");
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(theme::CYAN))
            .padding(Padding::horizontal(1))
            .title_top(Line::from(title))
            .title_bottom(Line::from(Span::styled(hint, theme::dim())));
        let inner = block.inner(area);
        f.render_widget(Clear, area);
        f.render_widget(block, area);

        if inner.width == 0 || inner.height == 0 {
            return self.drawn(area, inner, 0, working);
        }
        if let Some(e) = &self.err {
            let msg =
                Line::from(Span::styled(format!("session unavailable: {}", clean(e)), Style::new().fg(theme::RED)));
            f.render_widget(Paragraph::new(msg), inner);
            return self.drawn(area, inner, 0, working);
        }
        let Some(meta) = &self.meta else {
            f.render_widget(Paragraph::new(Line::from(Span::styled("loading…", theme::dim()))), inner);
            return self.drawn(area, inner, 0, working);
        };

        let header_line = meta_line(&self.id, meta);
        let header_rect = Rect::new(inner.x, inner.y, inner.width, 1);
        f.render_widget(Paragraph::new(header_line), header_rect);

        let body_area = Rect::new(inner.x, inner.y + 1, inner.width, inner.height.saturating_sub(1));
        if body_area.height == 0 {
            return self.drawn(area, inner, 0, working);
        }
        let mut no_motion = Motion::default();
        if self.transcript.is_empty() {
            let empty = if let Some(e) = &meta.error {
                Line::from(Span::styled(format!("error: {}", clean(e)), Style::new().fg(theme::RED)))
            } else {
                Line::from(Span::styled("no messages yet — type below to prompt this peer", theme::faint()))
            };
            f.render_widget(Paragraph::new(empty), body_area);
            return self.drawn(area, body_area, 0, working);
        }
        let (visible, start, _) = self.transcript.frame(body_area.width, body_area.height, phase, &mut no_motion, None);
        let pad = body_area.height.saturating_sub(visible.len() as u16);
        let target = Rect::new(body_area.x, body_area.y + pad, body_area.width, body_area.height - pad);
        f.render_widget(Paragraph::new(visible), target);
        self.drawn(area, body_area, start, working)
    }

    fn drawn(&self, area: Rect, inner: Rect, top: usize, working: bool) -> AttachDrawn {
        AttachDrawn { area, inner, id: self.id.clone(), top, text_len: self.seen_events, working }
    }

    /// The title's spans and whether the session on screen is working: the
    /// peer's state on its interactive session, the lane's own on a lane,
    /// with `n/m` among its sessions once it has lanes.
    fn title(&self, state: Option<Tile>, lanes: &[Lane]) -> (Vec<Span<'static>>, bool) {
        let head = Style::new().fg(theme::CYAN).add_modifier(Modifier::BOLD);
        let at = self.lane.as_ref().map_or(Some(0), |sid| lanes.iter().position(|l| &l.session == sid).map(|i| i + 1));
        let of = at.map(|i| format!(" ({}/{})", i + 1, lanes.len() + 1)).filter(|_| !lanes.is_empty());
        let (what, word, working, loud) = match (&self.lane, at) {
            (None, _) => {
                let what = if lanes.is_empty() { String::new() } else { " · interactive".into() };
                (what, state.map_or("gone", Tile::word).to_string(), state == Some(Tile::Working), false)
            }
            (Some(sid), Some(i)) => {
                let l = &lanes[i - 1];
                (format!(" · wake lane {}", clean(sid)), clean(&l.state), l.state == "working", l.attention.is_some())
            }
            (Some(sid), None) => (format!(" · wake lane {}", clean(sid)), "gone".into(), false, false),
        };
        let mut spans = vec![Span::styled(format!(" ⇄ {}{what} · {word}", self.id), head)];
        if loud {
            spans.push(Span::styled(" !", Style::new().fg(theme::RED).add_modifier(Modifier::BOLD)));
        }
        spans.push(Span::styled(format!("{} ", of.unwrap_or_default()), head));
        (spans, working)
    }
}

fn meta_line(peer: &str, m: &PeerSession) -> Line<'static> {
    let link = if m.attached { "attached" } else { "not attached" };
    let kind = if m.wake { "wake lane" } else { "session" };
    let sid = m.session.as_deref().map(clean).unwrap_or_else(|| "none yet".into());
    let mut text = format!("{peer}: {link}, {kind} {sid}");
    if let Some(t) = m.turn {
        let st = m.state.as_deref().map(clean).unwrap_or_else(|| "idle".into());
        let stop = m.stop.as_deref().map(|s| format!(" ({})", clean(s))).unwrap_or_default();
        text.push_str(&format!(" · turn {t} {st}{stop}"));
    }
    if let Some(ver) = &m.version {
        text.push_str(&format!(" · v{}", clean(ver)));
    }
    if let Some(cwd) = &m.cwd {
        text.push_str(&format!(" · {}", clean(cwd)));
    }
    Line::from(Span::styled(text, theme::faint()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lane(sid: &str, state: &str, attention: Option<&str>) -> Lane {
        Lane { session: sid.into(), state: state.into(), turn: 1, stop: None, attention: attention.map(str::to_string) }
    }

    fn title(a: &Attach, state: Option<Tile>, lanes: &[Lane]) -> (String, bool) {
        let (spans, working) = a.title(state, lanes);
        (spans.iter().map(|s| s.content.as_ref()).collect(), working)
    }

    #[test]
    fn the_title_names_the_session_on_screen_and_its_place_among_them() {
        let main = Attach::new("pi".into(), None);
        assert_eq!(title(&main, Some(Tile::Online), &[]), (" ⇄ pi · online ".into(), false));
        let lanes = [lane("w1", "waiting", Some("permission")), lane("w2", "working", None)];
        assert_eq!(title(&main, Some(Tile::Online), &lanes).0, " ⇄ pi · interactive · online (1/3) ");
        let w1 = Attach::new("pi".into(), Some("w1".into()));
        assert_eq!(title(&w1, Some(Tile::Online), &lanes), (" ⇄ pi · wake lane w1 · waiting ! (2/3) ".into(), false));
        let w2 = Attach::new("pi".into(), Some("w2".into()));
        assert_eq!(title(&w2, Some(Tile::Online), &lanes), (" ⇄ pi · wake lane w2 · working (3/3) ".into(), true));
        let pruned = Attach::new("pi".into(), Some("w9".into()));
        assert_eq!(title(&pruned, Some(Tile::Online), &lanes).0, " ⇄ pi · wake lane w9 · gone ");
    }

    #[test]
    fn tab_steps_lanes_only_when_composer_is_empty_and_esc_cancels_working_first() {
        let mut a = Attach::new("pi".into(), None);
        let tab = KeyEvent::from(KeyCode::Tab);
        assert!(matches!(a.key(tab, false, false, true), AttachKey::Ignored));
        assert!(matches!(a.key(tab, true, false, false), AttachKey::Ignored), "tab stays with non-empty composer");
        assert!(matches!(a.key(tab, true, false, true), AttachKey::Lane(true)));
        assert!(matches!(a.key(KeyEvent::from(KeyCode::BackTab), true, false, true), AttachKey::Lane(false)));
        let esc = KeyEvent::from(KeyCode::Esc);
        assert!(matches!(a.key(esc, false, true, true), AttachKey::Cancel), "first esc cancels working peer");
        assert!(matches!(a.key(esc, false, true, true), AttachKey::Close), "second esc returns to local");
    }
}
