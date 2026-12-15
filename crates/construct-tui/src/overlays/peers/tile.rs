//! One compact peer row for the ambient rail: its state (`pending`, `online`,
//! `working`, `away`, `stale`, `revoked`), open questions (`?2`), wake lanes
//! waiting for a human (`!1`, #418), and the model its calls use, marked
//! `(hub)` when the hub set it.
//!
//! The design choice: the state is derived here from the hub's plain facts
//! (registry standing, live link, turn, last seen), so the hub reports what
//! it knows and the words a person reads live in one pure function.

use super::types::{PeerRow, Standing};
use crate::theme;
use construct_core::hub_state::{PeerDisplay, Trust, peer_display};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

/// What the tile says about a peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tile {
    Expected,
    Pending,
    Online,
    Working,
    Away,
    Stale,
    Revoked,
}

impl Tile {
    pub(super) fn of(row: &PeerRow, now: u64) -> Self {
        match display(row, now) {
            PeerDisplay::Expected => Self::Expected,
            PeerDisplay::Pending => Self::Pending,
            PeerDisplay::Connected => Self::Online,
            PeerDisplay::Working => Self::Working,
            PeerDisplay::Away => Self::Away,
            PeerDisplay::Stale | PeerDisplay::Cached | PeerDisplay::Unknown => Self::Stale,
            PeerDisplay::Revoked => Self::Revoked,
        }
    }

    pub(super) fn word(self) -> &'static str {
        match self {
            Self::Expected => "expected",
            Self::Pending => "pending",
            Self::Online => "online",
            Self::Working => "working",
            Self::Away => "away",
            Self::Stale => "stale",
            Self::Revoked => "revoked",
        }
    }
}

/// The one classified peer display state from trust and connectivity.
pub(super) fn display(row: &PeerRow, now: u64) -> PeerDisplay {
    let trust = match row.standing {
        Standing::Expected => Trust::Expected,
        Standing::Pending => Trust::Pending,
        Standing::Pinned => Trust::Pinned,
        Standing::Revoked => Trust::Revoked,
    };
    peer_display(trust, row.connectivity, row.working, row.cached, row.last_confirmed, row.disconnected_at, now)
}

/// Glyph and colour for a classified peer display state.
pub(super) fn look(display: PeerDisplay) -> (&'static str, Color) {
    match display {
        PeerDisplay::Expected => ("○", theme::DIM),
        PeerDisplay::Pending => ("◆", theme::YELLOW),
        PeerDisplay::Connected => ("●", theme::GREEN),
        PeerDisplay::Working => ("◉", theme::CYAN),
        PeerDisplay::Away => ("◌", theme::ORANGE),
        PeerDisplay::Stale => ("◌", theme::FAINT),
        PeerDisplay::Cached => ("◇", theme::DIM),
        PeerDisplay::Unknown => ("○", theme::FAINT),
        PeerDisplay::Revoked => ("✕", theme::RED),
    }
}

/// The motion snapshots for the first `visible` peer rows.
pub(super) fn visible_rows(rows: &[PeerRow], now: u64, visible: usize) -> Vec<TileRow> {
    rows.iter()
        .take(visible)
        .map(|r| TileRow {
            id: r.id.clone(),
            state: Tile::of(r, now),
            questions: r.questions.len(),
            model: r.model.clone(),
        })
        .collect()
}

/// The tile's rows; empty when there are no peers (or no hub).
pub(super) fn lines(rows: &[PeerRow], now: u64, focused: Option<&str>) -> Vec<Line<'static>> {
    rows.iter()
        .map(|r| {
            let d = display(r, now);
            let (mark, color) = look(d);
            let id_style = if focused == Some(r.id.as_str()) {
                Style::new().fg(theme::CYAN).add_modifier(Modifier::BOLD)
            } else {
                Style::new().add_modifier(Modifier::BOLD)
            };
            let mut spans = vec![
                Span::styled(format!(" {mark} "), Style::new().fg(color)),
                Span::styled(r.id.clone(), id_style),
                Span::styled(format!(" {}", d.word()), Style::new().fg(color)),
            ];
            if let Some(code) = r.code.as_deref().filter(|_| d == PeerDisplay::Pending) {
                spans.push(Span::styled(
                    format!(" {code}"),
                    Style::new().fg(theme::YELLOW).add_modifier(Modifier::BOLD),
                ));
            }
            if !r.questions.is_empty() {
                spans.push(Span::styled(format!(" ?{}", r.questions.len()), Style::new().fg(theme::ORANGE)));
            }
            if r.attention() > 0 {
                let badge = Style::new().fg(theme::RED).add_modifier(Modifier::BOLD);
                spans.push(Span::styled(format!(" !{}", r.attention()), badge));
            }
            if let Some((model, set)) = &r.model {
                // The model's own name, without its provider path.
                let short = model.rsplit('/').next().unwrap_or(model);
                spans.push(if *set {
                    Span::styled(format!(" {short} (hub)"), Style::new().fg(theme::ACCENT2))
                } else {
                    Span::styled(format!(" {short}"), Style::new().fg(theme::DIM))
                });
            }
            spans.push(Span::raw(" "));
            Line::from(spans)
        })
        .collect()
}

/// One visible row of the peer tile, reported for `motion`.
#[derive(Clone)]
pub(crate) struct TileRow {
    pub(crate) id: String,
    pub(crate) state: Tile,
    pub(crate) questions: usize,
    pub(crate) model: Option<(String, bool)>,
}

#[cfg(test)]
fn text(l: &Line) -> String {
    l.spans.iter().map(|s| s.content.as_ref()).collect::<String>().trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::super::types::{Question, test_row as row};
    use super::*;

    #[test]
    fn states_follow_the_registry_the_link_and_the_clock() {
        use construct_core::hub_state::{AWAY_SECS, Connectivity};

        let pinned = |online, working, seen| PeerRow {
            online,
            working,
            connectivity: if online { Connectivity::Connected } else { Connectivity::Disconnected },
            last_confirmed: seen,
            disconnected_at: seen,
            ..row("pi", Standing::Pinned)
        };
        let at = 10_000;
        assert_eq!(Tile::of(&pinned(true, true, None), at), Tile::Working);
        assert_eq!(Tile::of(&pinned(true, false, None), at), Tile::Online);
        assert_eq!(Tile::of(&pinned(false, false, Some(at - 60)), at), Tile::Away);
        assert_eq!(Tile::of(&pinned(false, false, Some(at - AWAY_SECS)), at), Tile::Stale);
        assert_eq!(display(&pinned(false, false, None), at).word(), "unknown");
        assert_eq!(Tile::of(&row("x", Standing::Revoked), at), Tile::Revoked);
        assert_eq!(Tile::of(&row("x", Standing::Pending), at), Tile::Pending);
        let cached = PeerRow { connectivity: Connectivity::Unknown, cached: true, ..row("pi", Standing::Pinned) };
        assert_eq!(display(&cached, at).word(), "cached");
        assert_eq!(text(&lines(&[cached], at, None)[0]), "◇ pi cached");
    }

    #[test]
    fn a_pending_row_shows_its_code_and_open_questions_are_counted() {
        let join = PeerRow { code: Some("K7M-4QP".into()), ..row("old-pc", Standing::Pending) };
        let mut busy = PeerRow { working: true, ..row("pi", Standing::Pinned) };
        busy.questions = vec![Question { title: "t".into(), options: vec![] }];
        let l = lines(&[join, busy], 0, None);
        assert_eq!(text(&l[0]), "◆ old-pc pending K7M-4QP");
        assert_eq!(text(&l[1]), "◉ pi working ?1");
    }

    #[test]
    fn wake_lanes_waiting_for_a_human_get_a_badge_and_quiet_ones_none() {
        let lane = |attention: Option<&str>| super::super::types::Lane {
            session: "w".into(),
            state: "idle".into(),
            turn: 1,
            stop: None,
            attention: attention.map(str::to_string),
        };
        let quiet = PeerRow { lanes: vec![lane(None)], ..row("pi", Standing::Pinned) };
        let loud = PeerRow { lanes: vec![lane(Some("error")), lane(None)], ..row("pc", Standing::Pinned) };
        let l = lines(&[quiet, loud], 0, None);
        assert_eq!(text(&l[0]), "● pi online");
        assert_eq!(text(&l[1]), "● pc online !1");
        assert_eq!(l[1].spans[3].style.fg, Some(theme::RED));
    }

    #[test]
    fn the_model_shows_without_its_provider_and_an_override_is_marked() {
        let own = PeerRow { model: Some(("openrouter/vendor/big".into(), false)), ..row("pi", Standing::Pinned) };
        let set = PeerRow { model: Some(("small".into(), true)), ..row("pc", Standing::Pinned) };
        let l = lines(&[own, set], 0, None);
        assert_eq!(text(&l[0]), "● pi online big");
        assert_eq!(text(&l[1]), "● pc online small (hub)");
        assert_eq!(l[1].spans.iter().rev().nth(1).unwrap().style.fg, Some(theme::ACCENT2));
    }
}
