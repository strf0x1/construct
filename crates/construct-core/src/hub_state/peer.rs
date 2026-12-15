//! Peer trust, connectivity and their one display mapping (#529).

use serde::{Deserialize, Serialize};

/// Where a peer stands with this hub (trust, independent of connectivity).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trust {
    Expected,
    Pending,
    Pinned,
    Revoked,
}

/// Whether a live authenticated link exists right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Connectivity {
    /// An authenticated link is open.
    Connected,
    /// The hub observed a link end.
    Disconnected,
    /// No hub was reachable to observe the peer (cached or unknown).
    Unknown,
}

/// What one peer row says when trust and connectivity are shown together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerDisplay {
    Expected,
    Pending,
    Connected,
    Working,
    Away,
    Stale,
    Cached,
    Unknown,
    Revoked,
}

/// Pinned peers missing for longer than this are stale rather than away.
pub const AWAY_SECS: u64 = 15 * 60;

/// One pure transition for every peer view: trust first, then connectivity.
/// Missing local hub facts are `Unknown`, never a guess that the peer is down.
#[must_use]
pub fn peer_display(
    trust: Trust,
    connectivity: Connectivity,
    working: bool,
    cached: bool,
    last_confirmed: Option<u64>,
    disconnected_at: Option<u64>,
    now: u64,
) -> PeerDisplay {
    match trust {
        Trust::Revoked => PeerDisplay::Revoked,
        Trust::Pending => PeerDisplay::Pending,
        Trust::Expected => PeerDisplay::Expected,
        Trust::Pinned if cached => PeerDisplay::Cached,
        Trust::Pinned if connectivity == Connectivity::Connected => {
            if working {
                PeerDisplay::Working
            } else {
                PeerDisplay::Connected
            }
        }
        Trust::Pinned if connectivity == Connectivity::Unknown => PeerDisplay::Unknown,
        Trust::Pinned => match disconnected_at.or(last_confirmed) {
            Some(t) if now.saturating_sub(t) < AWAY_SECS => PeerDisplay::Away,
            Some(_) => PeerDisplay::Stale,
            None => PeerDisplay::Unknown,
        },
    }
}

impl PeerDisplay {
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Expected => "expected",
            Self::Pending => "pending",
            Self::Connected => "online",
            Self::Working => "working",
            Self::Away => "away",
            Self::Stale => "stale",
            Self::Cached => "cached",
            Self::Unknown => "unknown",
            Self::Revoked => "revoked",
        }
    }

    /// Actions that need a live control socket are unavailable while cached.
    #[must_use]
    pub const fn can_act(self) -> bool {
        !matches!(self, Self::Cached)
    }
}
