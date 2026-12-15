//! The ambient right-side rail (#517): a small, transparent stack of peer,
//! MCP and wake/script state on wide terminals, with a reserved right margin
//! so transcript prose never runs underneath it.
//!
//! The design choice: the rail owns layout and quiet display only; every
//! source is a read-only snapshot (`McpSnapshot`, `WakeSnapshot`) that never
//! blocks the draw, and the watcher's socket is polled after the first frame.

mod draw;
mod poll;

use crate::overlays::peers::Peers;
use construct_core::config::Paths;
use construct_core::tools::Catalog;
use construct_core::wake::WakeSnapshot;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::widgets::Paragraph;
use tokio::sync::mpsc;

pub(crate) use draw::Plan;
pub(crate) use poll::Msg;

/// Columns reserved on the right when the rail is active: 2 gap + rail.
pub(crate) const MARGIN: u16 = 32;
/// Width of the rail text itself, inside that margin.
pub(crate) const WIDTH: u16 = 30;
/// At or above this width the rail is available.
const MIN_WIDTH: u16 = 120;
/// Below this width the rail collapses (and stays collapsed until `MIN_WIDTH`).
const HIDE_BELOW: u16 = 110;

/// The persistent wakes and wake scripts a running watcher reports.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Watched {
    pub wakes: Vec<WakeSnapshot>,
    pub scripts: Vec<WakeSnapshot>,
}

/// The rail's own state: enabled by a user, visible by terminal width, and the
/// last watcher snapshot.
pub(crate) struct Rail {
    on: bool,
    shown_by_width: bool,
    shown: bool,
    watched: Option<Watched>,
}

impl Default for Rail {
    fn default() -> Self {
        Self { on: true, shown_by_width: false, shown: false, watched: None }
    }
}

impl Rail {
    /// Update width hysteresis, returning the transcript's right margin in
    /// columns (0 when hidden).
    pub(crate) fn observe(&mut self, width: u16) -> u16 {
        if width >= MIN_WIDTH {
            self.shown_by_width = true;
        } else if width < HIDE_BELOW {
            self.shown_by_width = false;
        }
        self.shown = self.on && self.shown_by_width;
        if self.shown { MARGIN.min(width.saturating_sub(40)) } else { 0 }
    }

    pub(crate) fn on(&self) -> bool {
        self.on
    }

    pub(crate) fn set_on(&mut self, on: bool) {
        self.on = on;
    }

    pub(crate) fn watched(&self) -> Option<&Watched> {
        self.watched.as_ref()
    }

    pub(crate) fn set_watched(&mut self, watched: Option<Watched>) {
        self.watched = watched;
    }

    /// Whether a countdown on screen needs a once-a-second redraw.
    pub(crate) fn ticking(&self, ephemeral: &[WakeSnapshot]) -> bool {
        if !self.shown {
            return false;
        }
        let timed = |w: &WakeSnapshot| !w.paused && w.next_fire_at.is_some();
        ephemeral.iter().any(timed)
            || self.watched.as_ref().is_some_and(|w| w.wakes.iter().chain(&w.scripts).any(timed))
    }
}

/// Start the watcher status poller after the first frame.
pub(crate) fn start(paths: Paths, tx: mpsc::UnboundedSender<Msg>) {
    tokio::spawn(poll::run(paths, tx));
}

/// Draw the rail's planned lines over `area` (no background fill).
pub(crate) fn render(f: &mut Frame, plan: &Plan) {
    f.render_widget(Paragraph::new(plan.lines.clone()), plan.area);
}

/// Build the rail plan for one frame: sections in order, only when non-empty,
/// clipped to the available height, with the peer rows' geometry for motion.
pub(crate) fn plan(peers: &Peers, catalog: Option<&Catalog>, rail: &Rail, area: Rect) -> Plan {
    let now = crate::overlays::peers::now();
    let focused = peers.focused().map(|f| f.id.to_string());
    let (hub_line, peer_lines, peer_rows) = peers.rail_lines(now, focused.as_deref());
    let mcp = catalog.map(|c| c.mcp_status()).unwrap_or_default();
    let ephemeral = catalog.map(|c| c.wake_snapshots()).unwrap_or_default();
    let mut wakes: Vec<WakeSnapshot> = ephemeral;
    if let Some(w) = rail.watched() {
        wakes.extend(w.wakes.iter().cloned());
        wakes.extend(w.scripts.iter().cloned());
    }
    draw::plan(hub_line.as_ref(), &peer_lines, &peer_rows, &mcp, &wakes, draw::now_ms(), area)
}
