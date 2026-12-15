//! The hub line and `/peer` summary shown in the TUI (#529).
//!
//! The design choice: the state machine lives in `construct_core::hub_state`;
//! this only turns its classified view into the two compact surfaces a person
//! reads, with the TUI's own explicit start action (`/peer start`).

use super::PeerRow;
use super::Peers;
use super::lanes;
use super::types::now;
use crate::theme;
use construct_core::hub_state::{Connectivity, HubAction, HubState, HubView, hub_reason, span};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

fn mark(view: &HubView) -> (&'static str, Color) {
    match view.state {
        HubState::Listening => ("●", theme::GREEN),
        HubState::Starting | HubState::WaitingProvider | HubState::Retrying => ("◌", theme::YELLOW),
        HubState::Stopped => ("○", theme::YELLOW),
        HubState::Unavailable | HubState::Failed => ("✗", theme::RED),
        HubState::NoPeers => ("○", theme::DIM),
    }
}

/// The concise hub status line for the ambient rail, absent while an unused
/// installation stays quiet.
pub(super) fn line(view: &HubView, peers: usize, now: u64) -> Option<Line<'static>> {
    if view.state.is_quiet(peers) {
        return None;
    }
    let (glyph, color) = mark(view);
    let mut text = match view.state {
        HubState::Listening => "hub listening".to_string(),
        HubState::Starting => "hub starting".to_string(),
        HubState::WaitingProvider => "hub waiting for provider".to_string(),
        HubState::Retrying => match view.retry_at {
            Some(at) => format!("hub retrying · {}", span(at.saturating_sub(now))),
            None => "hub retrying".to_string(),
        },
        HubState::Stopped => match view.action {
            Some(HubAction::StartService) => "hub stopped · /peer start".to_string(),
            _ => "hub stopped · /peer".to_string(),
        },
        HubState::Unavailable => "hub socket unavailable".to_string(),
        HubState::Failed => "hub needs attention".to_string(),
        HubState::NoPeers => return None,
    };
    if view.address_warning.is_some() {
        text.push_str(" · address mismatch");
    }
    Some(Line::from(vec![
        Span::styled(format!(" {glyph} "), Style::new().fg(color)),
        Span::styled(text, Style::new().fg(color).add_modifier(Modifier::BOLD)),
    ]))
}

/// Detailed, secret-free hub status for `/peer` with no peer named.
pub(super) fn summary(view: &HubView, peers: usize, now: u64) -> Option<String> {
    if view.state.is_quiet(peers) {
        return None;
    }
    let mut out = format!("hub: {}", view.state.label());
    if let Some(mode) = view.mode {
        out.push_str(&format!(" · {}", mode.label()));
    }
    if let Some(intended) = &view.intended_listen {
        out.push_str(&format!(" · intended {intended}"));
    }
    if let Some(bound) = &view.bound_listen {
        out.push_str(&format!(" · bound {bound}"));
    }
    if let Some(route) = view.route {
        out.push_str(&format!(" · {}", route.label()));
    }
    if let Some(reason) = hub_reason(view, now) {
        out.push_str(&format!("\nreason: {reason}"));
    }
    if let Some(at) = view.retry_at.filter(|_| view.state.control_reachable()) {
        out.push_str(&format!("\nretry in {}", span(at.saturating_sub(now))));
    }
    if let Some(last) = &view.last_failure {
        out.push_str(&format!("\nlast failure: {last}"));
    }
    if let Some(warning) = &view.address_warning {
        out.push_str(&format!("\nwarning: {warning}"));
    }
    if let Some(transition) = &view.last_transition {
        let why = transition.reason.as_deref().map(|r| format!(" ({r})")).unwrap_or_default();
        out.push_str(&format!("\nlast transition: {}{why}", transition.state.label()));
    }
    match view.action {
        Some(HubAction::StartService) => out.push_str("\nnext: `/peer start` or `construct hub start`"),
        Some(HubAction::InstallService) => {
            out.push_str("\nnext: `construct hub --install --listen <address>` or run `construct hub`");
        }
        Some(HubAction::StartForeground) => out.push_str("\nnext: run `construct hub`"),
        Some(HubAction::ProvideConnection) => {
            out.push_str("\nnext: bring the connection provider up; the listener retries automatically");
        }
        Some(HubAction::FixIdentity) => {
            out.push_str("\nnext: restore the installed hub.key from backup or remove the service");
        }
        Some(HubAction::CheckSocket) => out.push_str("\nnext: check the control socket and `construct hub status`"),
        _ => {}
    }
    Some(out)
}

impl Peers {
    /// Fold one hub snapshot into rows, cached marks and one transition notice.
    pub(super) fn on_hub(&mut self, view: HubView, mut rows: Vec<PeerRow>) -> Option<(Color, String)> {
        if view.state.is_cached() {
            for r in &mut rows {
                r.cached = true;
                r.online = false;
                r.working = false;
                r.connectivity = Connectivity::Unknown;
                r.questions.clear();
                r.code = None;
                r.expires = None;
            }
            self.popup.clear_set_aside();
        } else {
            for r in &mut rows {
                r.cached = false;
            }
        }
        let prev_state = self.hub.state;
        let prev_seen = self.hub_seen;
        self.rows = rows;
        self.popup.sync(&self.rows);
        let notice = self.notice(&view, prev_state, prev_seen);
        self.hub = view;
        let failed = if self.hub.state.control_reachable() { lanes::failed(&self.rows, &mut self.told) } else { None };
        match (notice, failed) {
            (Some((c, a)), Some(b)) => Some((c, format!("{a}\n{b}"))),
            (Some((c, a)), None) => Some((c, a)),
            (None, Some(b)) => Some((theme::RED, b)),
            (None, None) => None,
        }
    }

    /// A concise reason and next action when an action cannot reach the hub.
    pub(super) fn unavailable(&self) -> Option<(Color, String)> {
        if self.acts.is_none() || self.hub.state.control_reachable() {
            return None;
        }
        let reason = hub_reason(&self.hub, now()).unwrap_or_else(|| "no hub is running for this home".into());
        let next = match self.hub.action {
            Some(HubAction::StartService) => "start it with /peer start or `construct hub start`",
            Some(HubAction::InstallService) => {
                "install a service with `construct hub --install --listen <address>` or run `construct hub`"
            }
            Some(HubAction::FixIdentity) => "restore the installed hub.key from backup or remove the service",
            Some(HubAction::CheckSocket) => "check the control socket permissions and `construct hub status`",
            _ => "start the hub with `construct hub`",
        };
        Some((theme::YELLOW, format!("hub unavailable: {reason} · {next}")))
    }

    /// One notice per hub state/reason change; never on every poll, and quiet
    /// for an unused installation.
    fn notice(&mut self, view: &HubView, prev: HubState, prev_seen: bool) -> Option<(Color, String)> {
        let key = (view.state, view.reason.clone());
        self.hub_seen = true;
        if !prev_seen {
            self.hub_key = Some(key);
            return None;
        }
        if self.hub_key.as_ref() == Some(&key) {
            return None;
        }
        self.hub_key = Some(key);
        if self.rows.is_empty() && !view.state.control_reachable() {
            return None;
        }
        if view.state == HubState::Listening && prev != HubState::Listening {
            return Some((theme::CYAN, "⇄ hub listening: live view restored".into()));
        }
        if view.state.is_cached() {
            let reason = hub_reason(view, now()).unwrap_or_else(|| "hub stopped".into());
            let next = match view.action {
                Some(HubAction::StartService) => " · /peer start starts it",
                Some(HubAction::InstallService) => " · run `construct hub` or install a service",
                Some(HubAction::FixIdentity) => " · restore hub.key from backup",
                Some(HubAction::CheckSocket) => " · check the control socket",
                _ => "",
            };
            let color =
                if matches!(view.state, HubState::Stopped | HubState::NoPeers) { theme::YELLOW } else { theme::RED };
            return Some((color, format!("⇄ hub {}: {reason}{next} · known peers cached", view.state.label())));
        }
        if matches!(view.state, HubState::WaitingProvider | HubState::Retrying | HubState::Failed) {
            let reason = hub_reason(view, now()).unwrap_or_else(|| view.state.label().into());
            return Some((theme::YELLOW, format!("⇄ hub {}: {reason}", view.state.label())));
        }
        None
    }
}
