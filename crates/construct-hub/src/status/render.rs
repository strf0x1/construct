//! Human-readable `construct hub status` rendering (#360, #529).

use super::{PeerStatus, Status, left};
use crate::registry::Registry;
use crate::view::{self, Lane};
use construct_core::hub_state::{self, Connectivity, HubState};
use std::fmt::Write as _;

impl Status {
    /// Human-readable lines; `now` is unix seconds, for "seen 3m ago".
    #[must_use]
    pub fn render(&self, now: u64) -> String {
        let view = self.view();
        let mut out = String::new();
        match (view.state, &view.bound_listen, self.pid, self.running) {
            (HubState::Listening, Some(url), Some(pid), true) => {
                let _ = writeln!(out, "hub: running (pid {pid}), peers dial {url}");
            }
            (state, _, Some(pid), true) if state.control_reachable() => {
                let _ = writeln!(out, "hub: running (pid {pid}), no peer listener");
            }
            (HubState::Unavailable, _, _, _) => {
                let _ = writeln!(out, "hub: control socket unavailable");
            }
            (HubState::Failed, _, _, _) => {
                let _ = writeln!(out, "hub: needs attention");
            }
            _ => {
                let _ = writeln!(out, "hub: not running");
            }
        }
        if let Some(version) = &self.version {
            let _ = writeln!(out, "version: {version}");
        }
        if let Some(mode) = view.mode {
            let _ = writeln!(out, "mode: {}", mode.label());
        }
        if view.state != HubState::NoPeers || view.mode.is_some() {
            let _ = writeln!(out, "state: {}", view.state.label());
        }
        if let Some(intended) = &view.intended_listen {
            let _ = writeln!(out, "intended: {intended}");
        }
        if let Some(bound) = &view.bound_listen {
            let label = if self.running { "bound" } else { "last bound" };
            let _ = writeln!(out, "{label}: {bound}");
        }
        if let Some(route) = view.route {
            let _ = writeln!(out, "route: {}", route.label());
        }
        if let Some(reason) = hub_state::hub_reason(&view, now) {
            let _ = writeln!(out, "reason: {reason}");
        }
        if let Some(at) = view.retry_at.filter(|_| view.state.control_reachable()) {
            let _ = writeln!(out, "retry in {}", left(at.saturating_sub(now)));
        }
        if let Some(last) = &view.last_failure {
            let _ = writeln!(out, "last failure: {last}");
        }
        if let Some(previous) = &view.previous_listen {
            let _ = writeln!(out, "previous listener: {previous}");
        }
        if let Some(warning) = &view.address_warning {
            let _ = writeln!(out, "warning: {warning}");
        }
        if let Some(transition) = &view.last_transition {
            let when = if transition.at > 0 { format!(" {}", ago(now, transition.at)) } else { String::new() };
            let why = transition.reason.as_deref().map(|r| format!(" ({r})")).unwrap_or_default();
            let _ = writeln!(out, "last transition: {}{when}{why}", transition.state.label());
        }
        if let Some(action) = hub_state::hub_action(&view) {
            let _ = writeln!(out, "next: {action}");
        }
        let missing = if view.mode == Some(hub_state::HubMode::Managed) {
            "missing (restore hub.key from backup)"
        } else {
            "none yet (`construct hub key` creates it)"
        };
        let _ = writeln!(out, "key: {}", self.key.as_deref().unwrap_or(missing));
        let _ = writeln!(out, "socket: {}", self.socket);
        if let Some(url) = self.webhooks.as_deref().filter(|_| self.running) {
            let _ = writeln!(out, "webhooks: {url}<route>");
        }
        if let Some(until) = self.pairing_until.filter(|&u| u > now) {
            let _ = writeln!(out, "pairing: open for {}", left(until - now));
        }
        if self.peers.is_empty() {
            let _ = writeln!(out, "peers: none");
            return out;
        }
        let _ = writeln!(out, "peers:");
        for p in &self.peers {
            let link = match (self.running, p.connectivity) {
                (false, _) => "cached",
                (true, Some(Connectivity::Connected)) | (true, _) if p.online => "online",
                (true, Some(Connectivity::Disconnected)) => "offline",
                (true, _) => "unknown",
            };
            let seen = seen_text(p, now);
            let key =
                p.peer.key.as_deref().and_then(|k| k.get(..16)).map(|k| format!("  key {k}…")).unwrap_or_default();
            let code = p.code.as_deref().map(|c| format!("  code {c}")).unwrap_or_default();
            let llm = p
                .llm
                .as_ref()
                .map(|u| {
                    format!("  llm {} calls, {} in / {} out tokens", u.requests, u.prompt_tokens, u.completion_tokens)
                })
                .unwrap_or_default();
            let model =
                p.model().map(|(m, over)| format!("  model {m}{}", if over { " (set at the hub)" } else { "" }));
            let model = model.unwrap_or_default();
            let lanes = match p.lanes.iter().filter(|l| l.attention.is_some()).count() {
                _ if p.lanes.is_empty() => String::new(),
                0 => format!("  {} wake lanes", p.lanes.len()),
                n => format!("  {} wake lanes, {n} need attention", p.lanes.len()),
            };
            let budget = p.budget.as_ref().map(|b| format!("  {}", b.render())).unwrap_or_default();
            let held = if p.held > 0 { format!("  {} webhook(s) held", p.held) } else { String::new() };
            let ver = p.version.as_deref().map(|v| format!("  v{v}")).unwrap_or_default();
            let work = p
                .activity
                .as_ref()
                .filter(|_| p.working)
                .map(|a| {
                    let dur = a.started_at.map(|s| format!(" {}", left(now.saturating_sub(s)))).unwrap_or_default();
                    let step = a.detail.as_deref().map(|d| format!(" ({d})")).unwrap_or_default();
                    format!("  working{dur}{step}")
                })
                .unwrap_or_default();
            let _ = writeln!(
                out,
                "  {}  {}  {link}  {seen}{ver}{key}{code}{work}{model}{llm}{budget}{held}{lanes}",
                p.peer.id,
                p.peer.state.label()
            );
            if let Some(sudo) = &p.sudo {
                let cmd = sudo.ask.argv.iter().map(|a| clean_arg(a)).collect::<Vec<_>>().join(" ");
                let _ = writeln!(
                    out,
                    "    sudo prompt waiting (attempt {}/{}): sudo {}",
                    sudo.ask.attempt, sudo.ask.max_attempts, cmd
                );
            }
            let loud: Vec<Lane> = p.lanes.iter().filter(|l| l.attention.is_some()).cloned().collect();
            out.push_str(&view::lanes(&p.peer.id, &loud, "    "));
        }
        out
    }
}

/// Escape terminal control characters in a status-line command argument.
fn clean_arg(arg: &str) -> String {
    arg.chars().flat_map(|c| if c.is_control() { c.escape_default().collect::<Vec<_>>() } else { vec![c] }).collect()
}

/// Human honest time details for a peer row (#529).
fn seen_text(p: &PeerStatus, now: u64) -> String {
    let confirmed = p.last_confirmed.or_else(|| Registry::last_confirmed(&p.peer));
    let confirmed_text =
        confirmed.map_or_else(|| "last confirmed unknown".into(), |t| format!("last confirmed {}", ago(now, t)));
    match p.peer.disconnected_at {
        Some(at) => format!("{confirmed_text}, disconnected {}", ago(now, at)),
        None => format!("{confirmed_text}, disconnect unknown"),
    }
}

pub(super) fn ago(now: u64, then: u64) -> String {
    format!("{} ago", left(now.saturating_sub(then)))
}
