//! The read-only attach view of a peer's session: lies over the transcript's
//! rows only, so `/peer <name> <prompt>` can be typed while watching, and
//! esc, pgup/pgdn to scroll and, when the peer has wake lanes, tab and
//! shift-tab to step between its interactive session and each lane (#418)
//! are the only keys it takes. A prompt always goes to the interactive
//! session, whichever is on screen.

use super::tile::Tile;
use super::types::{Lane, clean};
use crate::markdown::wrap;
use crate::theme;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Padding, Paragraph};

/// The peer attach view as drawn this frame, for `motion`.
pub(crate) struct AttachDrawn {
    pub(crate) area: Rect,
    pub(crate) inner: Rect,
    pub(crate) id: String,
    pub(crate) top: usize,
    pub(crate) text_len: usize,
    pub(crate) working: bool,
}

/// What a key did to the attach view.
pub(super) enum AttachKey {
    Close,
    /// Step to the next session (true) or the previous one.
    Lane(bool),
    Consumed,
    Ignored,
}

/// The attach view: one peer's session, refreshed while it is open.
pub(super) struct Attach {
    id: String,
    /// The wake lane on screen; `None` is the interactive session.
    lane: Option<String>,
    text: String,
    scroll: usize,
}

impl Attach {
    pub(super) fn new(id: String, lane: Option<String>) -> Self {
        Self { id, lane, text: String::new(), scroll: 0 }
    }

    pub(super) fn id(&self) -> &str {
        &self.id
    }

    pub(super) fn lane(&self) -> Option<&str> {
        self.lane.as_deref()
    }

    pub(super) fn set_text(&mut self, text: String) {
        self.text = text;
    }

    /// `lanes`: the peer has wake lanes, so tab steps between sessions;
    /// without any, tab is left to the composer.
    pub(super) fn key(&mut self, k: KeyEvent, lanes: bool) -> AttachKey {
        match k.code {
            KeyCode::Esc => AttachKey::Close,
            KeyCode::Tab if lanes => AttachKey::Lane(true),
            KeyCode::BackTab if lanes => AttachKey::Lane(false),
            KeyCode::PageUp => {
                self.scroll = self.scroll.saturating_add(10);
                AttachKey::Consumed
            }
            KeyCode::PageDown => {
                self.scroll = self.scroll.saturating_sub(10);
                AttachKey::Consumed
            }
            _ => AttachKey::Ignored,
        }
    }

    /// Draw the attach view over `area`, the transcript's rows; `state` is
    /// the peer's, `lanes` its wake lanes.
    pub(super) fn render(&mut self, f: &mut Frame, area: Rect, state: Option<Tile>, lanes: &[Lane]) -> AttachDrawn {
        let (title, working) = self.title(state, lanes);
        let tab = if lanes.is_empty() { "" } else { " · tab next session" };
        let hint = format!(" esc close{tab} · pgup/pgdn scroll · /peer {} <prompt> sends ", self.id);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(theme::CYAN))
            .padding(Padding::horizontal(1))
            .title_top(Line::from(title))
            .title_bottom(Line::from(Span::styled(hint, theme::dim())));
        let inner = block.inner(area);
        let text = if self.text.is_empty() { "loading…".to_string() } else { clean(&self.text) };
        let w = inner.width as usize;
        let body: Vec<Line<'static>> =
            text.lines().flat_map(|l| wrap(vec![Span::raw(l.to_string())], w, vec![], vec![])).collect();
        // Pinned to the bottom, like the transcript; pgup walks back.
        let bottom = body.len().saturating_sub(inner.height as usize);
        self.scroll = self.scroll.min(bottom);
        let top = bottom - self.scroll;
        let shown: Vec<Line<'static>> = body.into_iter().skip(top).take(inner.height as usize).collect();
        f.render_widget(Clear, area);
        f.render_widget(block, area);
        f.render_widget(Paragraph::new(shown), inner);
        AttachDrawn { area, inner, id: self.id.clone(), top, text_len: self.text.len(), working }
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
    fn tab_steps_lanes_only_when_the_peer_has_some() {
        let mut a = Attach::new("pi".into(), None);
        let tab = KeyEvent::from(KeyCode::Tab);
        assert!(matches!(a.key(tab, false), AttachKey::Ignored), "tab is the composer's without lanes");
        assert!(matches!(a.key(tab, true), AttachKey::Lane(true)));
        assert!(matches!(a.key(KeyEvent::from(KeyCode::BackTab), true), AttachKey::Lane(false)));
    }
}
