//! The focused peer view's title and metadata header.

use super::*;

impl Attach {
    /// The title's spans and whether the session on screen is working: the
    /// peer's state on its interactive session, the lane's own on a lane,
    /// with `n/m` among its sessions once it has lanes.
    pub(super) fn title(
        &self,
        state: Option<Tile>,
        state_word: Option<&'static str>,
        lanes: &[Lane],
        cached: bool,
    ) -> (Vec<Span<'static>>, bool) {
        let head = Style::new().fg(if cached { theme::DIM } else { theme::CYAN }).add_modifier(Modifier::BOLD);
        let at = self.lane.as_ref().map_or(Some(0), |sid| lanes.iter().position(|l| &l.session == sid).map(|i| i + 1));
        let of = at.map(|i| format!(" ({}/{})", i + 1, lanes.len() + 1)).filter(|_| !lanes.is_empty());
        let missing = if cached { "cached" } else { "gone" };
        let (what, word, working, loud) = match (&self.lane, at) {
            (None, _) => {
                let what = if lanes.is_empty() { String::new() } else { " · interactive".into() };
                let word =
                    if cached { "cached" } else { state_word.or_else(|| state.map(Tile::word)).unwrap_or(missing) };
                (what, word.to_string(), !cached && state == Some(Tile::Working), false)
            }
            (Some(sid), Some(i)) => {
                let l = &lanes[i - 1];
                (format!(" · wake lane {}", clean(sid)), clean(&l.state), l.state == "working", l.attention.is_some())
            }
            (Some(sid), None) => (format!(" · wake lane {}", clean(sid)), missing.into(), false, false),
        };
        let mut spans = vec![Span::styled(format!(" ⇄ {}{what} · {word}", self.id), head)];
        if loud {
            spans.push(Span::styled(" !", Style::new().fg(theme::RED).add_modifier(Modifier::BOLD)));
        }
        spans.push(Span::styled(format!("{} ", of.unwrap_or_default()), head));
        (spans, working)
    }
}

pub(super) fn meta_line(peer: &str, m: &PeerSession, cached: bool) -> Line<'static> {
    let link = if m.attached { "attached" } else { "not attached" };
    let kind = if m.wake { "wake lane" } else { "session" };
    let sid = m.session.as_deref().map(clean).unwrap_or_else(|| "none yet".into());
    let cache = if cached { "cached · " } else { "" };
    let mut text = format!("{cache}{peer}: {link}, {kind} {sid}");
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
