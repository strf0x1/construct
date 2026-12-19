---
id: peer-sudo
status: built
surfaces: [tui]
depends: [crates/construct-peer/src/secret.rs, crates/construct-core/src/permission, crates/construct-core/src/acp/ask.rs, crates/construct-hub/src/conn.rs, crates/construct-hub/src/ops.rs, crates/construct-hub/src/control.rs, crates/construct-tui/src/overlays/peers, crates/construct-tui/src/overlays/ask/sudo.rs, crates/construct/src/cli/peer/secret.rs, crates/construct-dev/tests/peer_tui.rs]
---
# Peer sudo password dialog

When a peer's model invokes `sudo` on the peer's machine, the peer broker sends
a secret-prompt request to the hub over the pinned Noise-encrypted `secret`
channel. The hub stores only the non-secret `SudoAsk` metadata in memory and
shows it in the local TUI as a `⇄ SUDO · <peer>` popup with the same bounded,
scrollable, anti-spoofing masked password renderer as the local dialog. On
Enter the password goes once through the local `0600` hub control socket,
over the peer link, and to the peer's broker; it is never written to logs,
journals, status/session JSON, transcripts, config or process arguments.

## Sub-features

- `peer-sudo-prompt` the peer's `sudo` invocation opens a bounded `SUDO` popup labelled with the peer id and `about its own machine`.
- `peer-sudo-masked` typed or pasted text renders as bullets from a zeroized buffer and never reaches the composer or transcript notices.
- `peer-sudo-retry` wrong passwords send a new prompt with `Incorrect password — try again` and `attempt N/3`.
- `peer-sudo-deny` `Esc` denies the invocation without cancelling the peer turn; `Ctrl+C` cancels it.
- `peer-sudo-guardrails` the password is sent only over the hub control socket and Noise `secret` channel; status/session JSON, peer/hub logs, journals and tool output never contain it, and wake/background `sudo` stays refused.

## How to get to it (user POV)

- With a hub running and a pinned peer, prompt the peer to run a `sudo` command.
- In the local TUI, the `SUDO · <peer>` popup shows the exact command; type the password and press `enter`, or `esc` to deny.

## Done when

- A peer's `sudo` shows `⇄ SUDO · old-pc` with the target user, cwd and sanitized command, and typing renders masked bullets.
- A wrong password reopens the popup with the retry notice; the right one runs the peer's host sudo with `-S -k`, records a password-free `operation` row on the peer, and the password is absent from hub/peer logs, status/session JSON, the transcript and model requests.

## Driving it

Preconditions:

- `setup.sh` starts a hub and a peer with a fake host sudo expecting `pw42`, then leaves the peer waiting for approval. Recipe: `.agents/skills/verify-construct/recipes/peer-sudo`.

- **Peer sudo dialog.** Drive: `wait "SUDO · old-pc" 15000`, `type bad1`, `key enter`, `wait "Incorrect password — try again" 8000`, `type pw42`, `key enter`, `wait "sudo password sent" 8000`. Expect: `check.sh` prints `ok: peer sudo authenticated via masked hub dialog, retried wrong password, and leaked nothing`.

## Gotchas

- The popup keys are ignored for the first 450 ms after it appears; always `sleep 600` after the `wait`.
- The peer's model executes on the peer, so the password never appears in the local hub's model requests; check the peer journal and peer mock log instead.
- A wrong password is a new peer request id, so the popup reopens after the peer retries rather than reusing the old prompt.
