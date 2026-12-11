//! The `ctrl+g` peer switcher modal: lets a human jump between the local
//! session, any peer's interactive session, or any peer's wake lane without
//! typing `/peer` commands.
//!
//! The design choice: items are derived from the live `PeerRow` slice on every
//! key and draw, so peers joining, finishing turns or raising attention badges
//! update live while the modal is open.

mod draw;

use super::types::{Lane, PeerRow};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::TableState;

/// What a key did to the peer switcher.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum SwitchPick {
    Stay,
    Close,
    Local,
    Peer { id: String, lane: Option<String> },
}

#[derive(Clone)]
pub(super) enum Entry {
    Local { session: String, busy: bool, current: bool },
    Peer { row: PeerRow, current: bool },
    Lane { peer: String, lane: Lane, current: bool },
}

impl Entry {
    fn matches(&self, q: &str) -> bool {
        if q.is_empty() {
            return true;
        }
        let q = q.to_lowercase();
        match self {
            Self::Local { session, .. } => "local".contains(&q) || session.to_lowercase().contains(&q),
            Self::Peer { row, .. } => {
                row.id.to_lowercase().contains(&q)
                    || row.model.as_ref().is_some_and(|(m, _)| m.to_lowercase().contains(&q))
            }
            Self::Lane { peer, lane, .. } => {
                peer.to_lowercase().contains(&q) || lane.session.to_lowercase().contains(&q)
            }
        }
    }

    fn pick(&self) -> SwitchPick {
        match self {
            Self::Local { .. } => SwitchPick::Local,
            Self::Peer { row, .. } => SwitchPick::Peer { id: row.id.clone(), lane: None },
            Self::Lane { peer, lane, .. } => SwitchPick::Peer { id: peer.clone(), lane: Some(lane.session.clone()) },
        }
    }
}

/// Modal switcher between local and peers (and their wake lanes).
#[derive(Default)]
pub(super) struct Switcher {
    pub(super) query: String,
    pub(super) selected: usize,
    pub(super) table: TableState,
}

impl Switcher {
    pub(super) fn open(
        rows: &[PeerRow],
        local_session: &str,
        local_busy: bool,
        focused: Option<(&str, Option<&str>)>,
    ) -> Self {
        let mut s = Self::default();
        let items = entries(rows, local_session, local_busy, focused, "");
        if let Some(i) = items.iter().position(|e| match e {
            Entry::Local { current, .. } | Entry::Peer { current, .. } | Entry::Lane { current, .. } => *current,
        }) {
            s.selected = i;
        }
        s
    }

    pub(super) fn key(
        &mut self,
        k: KeyEvent,
        rows: &[PeerRow],
        local_session: &str,
        local_busy: bool,
        focused: Option<(&str, Option<&str>)>,
    ) -> SwitchPick {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let items = entries(rows, local_session, local_busy, focused, &self.query);
        let n = items.len();
        self.selected = if n > 0 { self.selected.min(n - 1) } else { 0 };
        match k.code {
            KeyCode::Esc => return SwitchPick::Close,
            KeyCode::Char('g' | 'c') if ctrl => return SwitchPick::Close,
            KeyCode::Up => {
                if n > 0 {
                    self.selected = (self.selected + n - 1) % n;
                }
            }
            KeyCode::Char('p') if ctrl => {
                if n > 0 {
                    self.selected = (self.selected + n - 1) % n;
                }
            }
            KeyCode::Down | KeyCode::Tab => {
                if n > 0 {
                    self.selected = (self.selected + 1) % n;
                }
            }
            KeyCode::Char('n') if ctrl => {
                if n > 0 {
                    self.selected = (self.selected + 1) % n;
                }
            }
            KeyCode::Enter => {
                return items.get(self.selected).map_or(SwitchPick::Close, Entry::pick);
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.selected = 0;
            }
            KeyCode::Char(c) if !ctrl && !alt => {
                self.query.push(c);
                self.selected = 0;
            }
            _ => {}
        }
        SwitchPick::Stay
    }
}

pub(super) fn entries(
    rows: &[PeerRow],
    local_session: &str,
    local_busy: bool,
    focused: Option<(&str, Option<&str>)>,
    query: &str,
) -> Vec<Entry> {
    let mut out =
        vec![Entry::Local { session: local_session.to_string(), busy: local_busy, current: focused.is_none() }];
    for row in rows {
        out.push(Entry::Peer { row: row.clone(), current: focused == Some((row.id.as_str(), None)) });
        for lane in &row.lanes {
            out.push(Entry::Lane {
                peer: row.id.clone(),
                lane: lane.clone(),
                current: focused == Some((row.id.as_str(), Some(lane.session.as_str()))),
            });
        }
    }
    out.into_iter().filter(|e| e.matches(query)).collect()
}

#[cfg(test)]
mod tests {
    use super::super::types::{Standing, test_row};
    use super::*;

    #[test]
    fn switcher_filters_peers_and_lanes_and_selects_targets() {
        let mut pi = test_row("pi", Standing::Pinned);
        pi.lanes = vec![Lane {
            session: "wake-nightly".into(),
            state: "idle".into(),
            turn: 2,
            stop: Some("error".into()),
            attention: Some("error".into()),
        }];
        let rows = vec![pi, test_row("mac-mini", Standing::Pinned)];
        let mut s = Switcher::open(&rows, "s1", false, None);
        assert_eq!(s.key(KeyEvent::from(KeyCode::Down), &rows, "s1", false, None), SwitchPick::Stay);
        assert_eq!(
            s.key(KeyEvent::from(KeyCode::Enter), &rows, "s1", false, None),
            SwitchPick::Peer { id: "pi".into(), lane: None }
        );
        for c in "nightly".chars() {
            s.key(KeyEvent::from(KeyCode::Char(c)), &rows, "s1", false, None);
        }
        assert_eq!(
            s.key(KeyEvent::from(KeyCode::Enter), &rows, "s1", false, None),
            SwitchPick::Peer { id: "pi".into(), lane: Some("wake-nightly".into()) }
        );
    }
}
