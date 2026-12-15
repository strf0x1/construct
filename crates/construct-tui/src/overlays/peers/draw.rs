//! Drawing the focused peer view, popup and switcher, and the rail's peer lines.

use super::*;

impl Peers {
    /// The hub line, compact peer rows for the ambient rail, and their motion snapshots.
    pub(crate) fn rail_lines(
        &self,
        now: u64,
        focused: Option<&str>,
    ) -> (Option<Line<'static>>, Vec<Line<'static>>, Vec<TileRow>) {
        let hub = hub::line(&self.hub, self.rows.len(), now);
        let lines = tile::lines(&self.rows, now, focused);
        let rows = tile::visible_rows(&self.rows, now, lines.len());
        (hub, lines, rows)
    }

    /// Draw the focused view and popup over `area`; the peer list is in the rail.
    pub(crate) fn draw(&mut self, f: &mut Frame, area: Rect, popup: bool, phase: f32) -> Drawn {
        let at = now();
        let cached = self.hub.state.is_cached();
        let reason = cached.then(|| hub_reason(&self.hub, at)).flatten();
        let attach = self.attach.as_mut().map(|a| {
            let row = self.rows.iter().find(|r| r.id == a.id());
            let lanes = row.map_or(&[][..], |r| &r.lanes[..]);
            a.render(
                f,
                area,
                AttachView {
                    state: row.map(|r| Tile::of(r, at)),
                    state_word: row.map(|r| tile::display(r, at).word()),
                    lanes,
                    phase,
                    cached,
                    reason: reason.as_deref(),
                },
            )
        });
        let (popup_drawn, decision) = self.popup.draw(f, area, &self.rows, popup, phase, at);
        Drawn { tile: None, popup: popup_drawn, decision, attach }
    }

    /// Draw the `ctrl+g` switcher modal over `modal_area`, if open.
    pub(crate) fn draw_switcher(&mut self, f: &mut Frame, modal_area: Rect, local_session: &str, local_busy: bool) {
        let cur = self.attach.as_ref().map(|a| (a.id().to_string(), a.lane().map(str::to_string)));
        if let Some(sw) = self.switcher.as_mut() {
            let focused = cur.as_ref().map(|(id, l)| (id.as_str(), l.as_deref()));
            sw.render(f, modal_area, &self.rows, local_session, local_busy, focused);
        }
    }
}
