# 0096 — Peer `sudo` prompts over a dedicated secret channel

Status: accepted. 2026-12-17. Extends ADR 0091.

## Context

ADR 0091 added host-side `sudo` authentication with a masked local TUI
dialog. It left remote peer sessions refusing `sudo` until a secret-input
extension existed in the shared ACP contract. Peer sessions run their agent
headless on the remote machine and are driven by the hub as an ACP client;
the human is at the hub's local TUI, not on the peer.

Putting a password through `session/request_permission` or an ordinary ACP
extension would make it a JSON-RPC line the hub's transcript, status views and
question store could expose, and would extend the shared Deck-Construct ACP
contract just to carry a construct-to-construct secret. The hub already has
construct-specific encrypted channels for model calls, wakes and wake scripts
(`llm`, `wake`, `script`), outside `sprawlcommons-acp` (ADR 0072).

## Decision

### 1. A dedicated `secret` channel between hub and peer

Add `Channel::Secret` (tag 6) to `construct-peer`'s encrypted envelope
vocabulary:

- `Msg::Prompt { id, ask }` — peer to hub, with the non-secret `SudoAsk`
  fields only (`argv`, resolved command, target user/group, canonical `cwd`,
  attempt, max attempts, retry notice).
- `Msg::Cancel { id }` — peer to hub when the asking turn is cancelled.
- `Msg::Answer { id, reply }` — hub to peer, with `Reply::Secret { password }`
  or `Denied` / `Cancelled` / `Unsupported`.

The hub accepts a prompt only from a pinned, joined peer on its current link,
keeps at most one pending prompt per peer in memory, and exposes only the
`SudoAsk` metadata in `PeerStatus.sudo` / `SessionView` for the TUI. The
password is never in status, session views, questions, feeds, registry,
journal, errors or logs. `Reply` and `SecretAnswer` redact in `Debug`.

### 2. Peer ACP server plumbing

`acp::server::serve_with_wakes` takes an optional `Arc<dyn SecretPrompt>`
(`construct-core` permission module) supplied only by `construct peer`. The
interactive prompt turn's `ClientAsk` receives it; wake turns keep `ClientAsk`
without one, so background/wake `sudo` stays refused (ADR 0091). When the
secret transport is linked and available, `ClientAsk::supports_secret`
returns true and `ask_secret` forwards to it; otherwise `SecretReply::Unsupported`
and the broker refuses cleanly.

The peer process bridges the transport to the `secret` channel with pending
peer-local request ids. A dropped asking future sends `Cancel`; a link loss
resolves all pending prompts as cancelled. `construct acp` (stdio/Deck) passes
no secret transport and remains refused.

### 3. Human input path: hub control socket and TUI popup

The peer's `SudoAsk` metadata reaches the TUI through the hub's existing
`Status` poll (`PeerStatus.sudo`, carrying the peer's opaque request id). The
TUI opens a dedicated peer `SUDO` popup that reuses the local dialog's
bounded, scrollable, anti-spoofing, masked renderer with a peer badge and
"about its own machine" wording.

The password is submitted once via a new control-socket request,
`Request::SecretAnswer { id, request, answer }`, over the existing `0600`
Unix socket inside the `0700` home. `construct hub answer` does not accept a
password on argv; v1 is TUI-only. The poller sends secrets on a channel that
bypasses `Act` (whose confirmations become transcript notices); key and paste
routing go only to the popup's zeroized buffer, never the composer. Esc
denies, Ctrl+C cancels, Enter submits; the first 450 ms input guard applies.

## Security invariants

- Passwords exist only in RAM at the TUI buffer, control-socket request, hub
  link task, peer bridge and existing broker pipe; `Zeroizing`/`SecretReply`
  drop behavior applies where the types support it.
- Transit is the pinned peer's Noise-encrypted link (`Channel::Secret`), not
  an ACP line. The hub process and remote peer necessarily see the password;
  the dialog names the peer and exact command.
- Never stored or logged: peer journal has only the existing password-free
  `Event::Operation` `sudo` row; hub `Status`/`SessionView` JSON and CLI text
  carry metadata only; no control-socket response echoes the secret.
- A stale answer is refused (peer, link connection id and request id must
  match); detach/link loss clears pending prompts and resolves waiters as
  cancelled. Wake lanes, background jobs, headless runs and ACP-only clients
  stay refused. Every `sudo` invocation still passes `-k` and retries up to
  3 attempts, with output scrubbed by the existing broker.

## Consequences

- Peer sessions can authenticate `sudo` with a masked local TUI dialog while
  keeping the shared ACP contract unchanged.
- The hub and peer wire protocol gain one encrypted channel (tag 6);
  `Control::JoinAck` advertises `secret`, so an old hub leaves a new peer's
  `sudo` cleanly refused instead of receiving an unknown channel. Older peers
  never send it.
- `sed`/scripts cannot supply the password: only interactive TUI input.

## Evidence

- Unit tests: `construct-peer/src/secret.rs`, `construct-core/src/acp/ask.rs`,
  `construct-hub/src/control.rs`, `construct-tui/src/overlays/peers/panel/mod.rs`,
  `construct-peer/tests/wire_contract.rs`.
- E2E: `construct-dev/tests/peer_tui.rs`
  (`a_peer_sudo_prompt_gets_a_masked_password_and_retries_without_leaking_it`).
