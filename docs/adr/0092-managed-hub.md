# 0092 — An opt-in hub service with independent listener readiness

Status: accepted. 2026-12-14. #528. Extends ADRs 0069, 0070, 0076 and 0077.

## Context

An installed peer can outlive the machine hosting its hub. It redials after
a reboot, but the hub was a foreground command and its listener selection
lived in a shell. Bringing the hub back on loopback leaves a tailnet peer
waiting. Service startup can also precede the network by minutes. A tunnel
may expose a different address from the one the hub binds.

## Decision

- Installation is explicit, once per Construct home. Opening the TUI never
  installs a service or opens a port. Foreground startup keeps its synchronous
  bind and failure behavior. A user job runs the existing executable in
  place, with an absolute home. Its label includes a digest of the canonical
  home. A job for another home cannot displace it.
- The manager owns crash recovery. A macOS LaunchAgent starts at login.
  A Linux systemd user unit starts with the user manager, at boot when the
  operator has enabled lingering. Installation leaves account-wide login
  settings alone. `hub stop` disables and stops the job, including across
  restarts. `hub start` explicitly enables it. Uninstall keeps the binary,
  keys and registry.
- `hub/service.json` stores the listener selector and expected controller
  public key. Installed homes refuse a missing or different key. No model
  credentials or shell environment are copied into the job. The macOS
  LaunchAgent sets `TERM=xterm-256color` beside `HOME` and `CONSTRUCT_HOME`
  because the Tailscale GUI CLI prints a plain-text error and exits 0 instead
  of JSON without a terminal type, which would leave a `--listen tailscale`
  hub waiting for a provider it cannot probe. The hub still holds the sole
  instance lock and uses the same registry and session replay.
- A managed process starts local control independently of peer listener
  readiness. Report the intended address, actual bound URL if any, and
  observed provider readiness separately. Direct sockets, including tunnel
  origins, have unknown external route health. A local provider reporting
  ready makes no promise about the path to a particular peer.
- Retry provider and bind failures with jittered exponential backoff capped
  at 30 seconds. Probe Tailscale while accepting links. Retire the listener
  when the provider disappears or its address changes. Keep control,
  sessions and existing links alive under normal keepalive rules. Rebind
  only the requested endpoint. Save the last bound URL for address-change
  warnings. An invite without an explicit URL needs a bound listener on a
  running hub. Offline invites can use the installed selector.
- The additive status fields are optional for older hubs. Service management,
  credentials and listener selection stay on the host. No peer wire or ACP
  protocol changes.

## Consequences

A stable address lets existing peers redial without pairing. An address
change still needs an operator to update peers using a literal URL. A tunnel
operator supplies the external URL. The hub does not provision a tunnel.
A login service needs credentials accessible to that account without the
installing shell. A different executable location requires reinstalling.

## Evidence

`crates/construct-dev/tests/hub_service.rs` exercises delayed readiness,
provider loss, port contention, service management, address changes, identity
and session preservation. `peer_acp.rs` covers the mid-turn crash and
single execution. The manual reboot procedure is in `docs/peer-drop.md`.

A real reboot check on 2026-12-15 used the v0.9.2 release binary:

- A Linux peer (systemd user unit, lingering enabled) rebooted while the
  macOS hub stayed up. The unit came back active with the new binary, the
  peer redialled with its pinned key, and the hub reattached the existing
  session at its prior turn with no duplicate submission or model call.
- The macOS hub host (managed LaunchAgent with `--listen tailscale`) then
  rebooted while that peer stayed up. After login the LaunchAgent started
  the hub, which bound the tailnet listener after startup provider probes
  and reattached the same session and pinned peer with the same controller
  key and no duplicate work.
