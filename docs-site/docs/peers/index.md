---
title: Hub and peers overview
---

# Hub and peers overview

A hub lets one machine hold the model keys and drive agents on other machines. A peer is a construct binary on another box that dials the hub, runs an agent there, and takes its prompts from you. The link is end-to-end encrypted, the peer opens no inbound port, and a peer can be revoked without touching the remote machine.

## The hub

The hub is a process in your construct home: `construct hub`. It owns four things:

- **A keypair.** `$CONSTRUCT_HOME/hub.key` (default `~/.construct/hub.key`) holds the hub's X25519 private key, mode `0600`. `construct hub key` prints the public half. Back it up: losing it orphans peers.
- **A registry.** `$CONSTRUCT_HOME/hub/peers.json` records one row per peer id: pinned public key, state (`expected`, `pinned`, `revoked`), last seen, and last session and turn. Only the hub writes it. `construct hub status` reads it even when no hub runs.
- **A listener.** Peers dial a WebSocket address. The default `127.0.0.1:9443` is local only. `--listen tailscale` binds the tailnet IPv4 on 9443; `--listen tailscale:<port>` picks another port; `--listen 192.168.1.20:9443` gives a LAN address. Plain `ws://` is normal; `wss://` is for a tunnel that wants TLS.
- **A control socket.** `$CONSTRUCT_HOME/hub.sock`, mode `0600`, newline-delimited JSON, used by the CLI, TUI and `peer` tool.

One hub per home is enforced by a lock the kernel drops on process death. The TUI's peers tile shows state, presence, working turns and open questions; `/peer <name>` opens the session. Answers come only from that popup or `construct hub answer`.

## The peer

A peer is the same binary with the `peer` feature, on the other machine. On first run it creates `$CONSTRUCT_HOME/peer.key`, a static X25519 key, mode `0600`. It dials the hub, runs a Noise IK handshake, then runs a full agent loop locally. The hub sends prompts and receives ACP updates. A lost link is a detach, not a shutdown: the peer keeps its session and running turn and redials with backoff.

Its tools work in `--cwd` or the directory it started in, not on the hub.

## The stamp

`construct build` appends a stamp to an already-built binary:

```text
[binary][TOML payload][sha256 32B][length 4B][CNSTPEER 8B]
```

The payload carries `[peer]` values (`url`, `hub_key`, `id`, optional `cwd`, sandbox preset) and a `[config]` table, `llm = "hub"` by default. It carries no secret. The trailer is checked at startup; a truncated or altered stamp is refused before any command runs. A stamped binary with no arguments is `construct peer`; peer flags such as `--install` also work.

`construct build --invite` mints a single-use token and prints one line:

```sh
CONSTRUCT_JOIN=<token> ./construct-pi
```

The token is 16 random bytes in hex, valid 15 minutes by default, and the registry stores only its SHA-256. It travels inside the encrypted `Hello`, never in a URL. A matching unexpired token pins the peer's key and spends the invite. Later connections need neither token nor approval.

For another target, `--target <triple>` fetches the published `construct-<target>-bare`, checks it against the published `.sha256`, and caches it in `$CONSTRUCT_HOME/cache/release/<version>/`. `--from <path>` stamps a local binary instead.

## The handshake and its guarantees

Both sides prove their static keys in a Noise IK handshake. The peer knows the hub's public key from its stamp. The hub learns the peer's key and accepts it only if that key is pinned for the id, a valid token arrives in `Hello`, or you approve the join. A known id with a different key is closed and its row left untouched.

- **End-to-end encryption and authentication.** Application data is inside Noise, so a tunnel, proxy or LAN observer sees ciphertext.
- **The token is single use.** Checked inside the encrypted channel, hashed at rest, cleared when spent. Expired or wrong tokens are refused; five wrong tokens burn the slot.
- **The peer key is pinned.** The first accepted join fixes the id to one public key. Another key cannot silently take over the id.
- **No inbound port on the peer.** The peer always dials out. The remote firewall needs no rule.

TLS is a transport convenience for tunnels, not the security boundary. With `wss://` the peer still checks the certificate against the system trust store and clock.

## Model proxying

A stamped peer defaults to `llm = "hub"`. It starts a loopback gateway on `127.0.0.1:0` and points every model client at it. Calls travel over the `llm` channel to the hub, which resolves the selector against its own config, reads its own API key, calls the provider and relays status and body back. The peer holds no provider key.

The hub counts requests, prompt and completion tokens and reported cost per peer, shown in `construct hub status`. `[hub.budget]` or `[hub.budgets.<id>]` caps a peer; a call over the ceiling is refused with `429 budget_exceeded` before it reaches the provider. `construct hub model <peer> <selector>` overrides the next call; `--clear` returns to the peer's own choice. A peer with `llm = "local"` uses its own key and keeps working through a hub outage.

## Sessions and wake lanes

The hub drives one interactive ACP session per peer, plus any wake lanes the peer starts on its own from wake triggers. A prompt is written to the registry before it is sent and carries an idempotency key, so a reconnect or hub restart resends it without running it twice. The turn runs on the peer even if the hub or the command goes away.

`construct hub sessions <peer>` lists the interactive session and wake lanes, marking lanes that need a human. `construct hub session <peer>` shows the transcript, turn state and open questions. `construct hub answer <peer> <option>` answers one. The coordinator's `peer` tool can list, send, read status and cancel, but cannot answer, approve, revoke or stamp.

## Revocation

`construct hub revoke <peer>` marks the key refused. A connected peer is told `Revoke`, deletes `peer.key`, records why in `~/.construct/peer.stopped`, and exits 77 so a service manager does not restart it. A peer that was offline is told the same on its next handshake; it completes the handshake only to receive that verdict. The old key stays refused and the id stays pinned to it, so a copied binary cannot rejoin silently. A new join needs `construct hub invite <id>` and a new key.

## What runs where

```text
laptop (hub)                        raspberry pi (peer)
+----------------------------+      +----------------------------+
| construct hub              |      | construct-pi               |
| hub.key, hub/peers.json    |<---- | peer.key                   |
| provider keys, config.toml | ws   | agent, tools, workspace    |
| control socket, webhooks   |      | no inbound port            |
+----------------------------+      +----------------------------+
```

[A real deployment](walkthrough.md).