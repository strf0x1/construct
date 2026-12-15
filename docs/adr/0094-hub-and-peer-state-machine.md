# 0094 — One explicit hub and peer state machine for CLI and TUI

Status: accepted. 2026-12-14. #529. Builds on ADRs 0069, 0074, 0092.

## Context

`construct hub status` could read the registry while the hub was stopped,
but the TUI's poller collapsed socket errors and an absent hub into an empty
list. A stopped hub could hide every known peer with no explanation, and a
missing local hub was easy to read as every peer being down. Listener
readiness from #528 (`starting`, `waiting`, `listening`) lived only in the
hub's CLI status, not in the peer views.

## Decision

- `construct_core::hub_state` owns the pure classification shared by the
  hub CLI, the binary's `PeerHub` adapter and the TUI: `no_peers`, `stopped`,
  `unavailable`, `starting`, `waiting_provider`, `retrying`, `listening`
  and `failed`, with mode, intended/bound endpoints, route health, retry
  time, recent failure, last transition and a known address warning. Trust
  (expected, pending, pinned, revoked) and connectivity (connected,
  disconnected, unknown) are separate values; `peer_display` is the one
  mapping from them to the tile word.
- A missing local hub never turns a pinned peer into an offline or untrusted
  one. Offline status reads the registry and marks rows `cached`; the TUI
  keeps known rows in the tile, switcher and focused view, discards stale
  approval/question popups (pending state is never persisted), refuses
  actions that need the control socket with a reason and next action, and
  notices only on a state/reason change. An unused installation stays quiet.
- A stopped managed service offers an explicit `/peer start` (calling the
  installed job without printing into the TUI) or names startup setup when
  no service exists. Starting never implies re-pairing.
- `Status` gains the classified view as additive flattened fields
  (`state`, `mode`, `intended_listen`, `bound_listen`, `route`, `retry_at`,
  `last_failure`, `last_transition`, `action`, `address_warning`), keeping
  the older fields for older readers. The hub persists the view in
  `hub/state.json` without keys or config secrets, so offline status keeps
  the last transition, bound endpoint and failure context after a stop or
  crash.
- The registry records `last_activity` (confirmed authenticated traffic,
  saved at most once a second) and `disconnected_at` (observed link end)
  beside the legacy `last_seen`. An abrupt hub exit leaves no invented
  disconnect time; the UI says last confirmed activity and that the
  disconnect is unknown.

## Consequences

The TUI and CLI cannot drift into different names for the same failure.
Older hubs still parse in new clients (missing classified fields are
synthesized from the legacy fields), and older clients ignore the extra
fields. A cached view has no live actions until the control socket returns,
and recovery is automatic on the next poll.

## Evidence

Unit tests in `construct-core/src/hub_state.rs` and `construct-tui`'s peers
module cover every transition, cached rows, stale prompt discard and one
notice per transition. End to end: `construct-dev/tests/hub.rs` (CLI JSON,
stopped vs unavailable socket, cached rows), `hub_service.rs` (managed
startup/waiting/listening transitions and address warning),
`peer_acp.rs` (abrupt exit has no observed disconnect) and `peer_tui.rs`
(hub loss, cached focused view, disabled actions, automatic recovery and
session reattachment). The `verify-construct` recipe `peer-outage` drives a
pinned peer through hub loss, delayed provider readiness, explicit
`/peer start`, reconnection and session reattachment, checking `hub status
--json`, the peer journal and the peer model requests alongside the screen.
