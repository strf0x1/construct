//! Human-readable, secret-free hub state text (#529).

use super::{HubAction, HubState, HubView, RouteHealth};

/// Concrete address mismatches only: hostnames such as `localhost` may resolve
/// to the bound IP, so both sides must be literal `host:port` endpoints.
pub(super) fn address_mismatch(intended: &str, bound: &str) -> Option<String> {
    let intended = intended.parse::<std::net::SocketAddr>().ok()?;
    let bound = bound.strip_prefix("ws://")?.parse::<std::net::SocketAddr>().ok()?;
    if intended == bound {
        return None;
    }
    Some(format!(
        "listener is bound on {bound} but the intended address is {intended}; check --listen and update peers that dial it"
    ))
}
/// A concise, secret-free reason for the state, when there is one.
#[must_use]
pub fn hub_reason(view: &HubView, now: u64) -> Option<String> {
    if let Some(reason) = &view.reason {
        return Some(reason.clone());
    }
    match view.state {
        HubState::Stopped => Some("no hub is running for this home".into()),
        HubState::Starting => Some("waiting for the listener to start".into()),
        HubState::WaitingProvider => Some("waiting for a connection provider".into()),
        HubState::Retrying => view
            .retry_at
            .map(|at| format!("listener bind will be retried in {}", span(at.saturating_sub(now))))
            .or_else(|| Some("listener bind will be retried".into())),
        HubState::Listening => {
            let route = view.route.unwrap_or(RouteHealth::Unknown);
            Some(route.label().to_string())
        }
        HubState::Unavailable => Some("the control socket could not be reached".into()),
        HubState::Failed => Some("the hub needs attention".into()),
        HubState::NoPeers => None,
    }
}

/// What the operator can type to move forward.
#[must_use]
pub fn hub_action(view: &HubView) -> Option<String> {
    match view.action? {
        HubAction::StartService => Some("start it with `construct hub start`".into()),
        HubAction::InstallService => {
            Some("install a service with `construct hub --install --listen <address>` or run `construct hub`".into())
        }
        HubAction::StartForeground => Some("start it with `construct hub`".into()),
        HubAction::Wait => view.retry_at.map(|at| format!("next attempt at unix time {at}")),
        HubAction::ProvideConnection => Some("bring the provider up; the listener retries automatically".into()),
        HubAction::FixIdentity => Some("restore the installed hub.key from backup or remove the service".into()),
        HubAction::CheckSocket => Some("check the control socket permissions and `construct hub status`".into()),
    }
}

/// Coarse duration: `40s`, `3m`, `2h`, `1d`.
#[must_use]
pub fn span(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}
