---
title: Hub and peers overview
---

# One terminal, two machines

Your laptop runs the **hub**. A **peer** runs construct on another machine and connects back to the hub. When you ask the Pi about a backup, its agent reads files on the Pi. You follow the work from your laptop.

[Connect a Raspberry Pi →](walkthrough.md){ .md-button }

## Work from the terminal UI

With the hub running, open a second terminal on your laptop and run `construct` using the same construct home.

1. Press **Ctrl+G** and select the Pi, or type `/peer pi` if you named it `pi`.
2. Check the cyan input area for the target name. Your next message goes there.
3. Ask a question that the Pi can answer locally.

> Check free space on the filesystem containing this directory. Report the mount point and available space. Don’t delete anything.

Watch for the command and its result in the peer transcript. Use **Ctrl+O** to expand tool details. A permission question means the peer needs a decision before it can continue.

**Esc cancels work on a busy peer.** When the peer is idle, Esc returns you to the local session. To look elsewhere while work continues, use **Ctrl+G**.

## Let the local agent coordinate

Once you have two peers, return to the local session. Try this with peers called `pi` and `nas`.

> Ask pi and nas to check free space in their work directories. Wait for both replies and show me a table with machine, mount point and space available.

The local agent can send prompts, check progress and cancel work with the `peer` tool. It wakes when a reply arrives. If a peer needs permission, you make that decision.

## Check from a shell

```sh
construct hub status
construct hub session pi
```

Look for `pi` online in the first command and its transcript in the second. If it’s away, check the peer process before sending more work.

## What the hub owns

The hub is a process in your construct home. It keeps four things:

| Path or process | What it is |
|---|---|
| `$CONSTRUCT_HOME/hub.key` | The hub's X25519 private key, mode `0600`. Back it up; losing it orphans every peer. |
| `$CONSTRUCT_HOME/hub/peers.json` | One registry row per peer id: pinned key, state (`expected`, `pinned`, `revoked`), last seen, last session and turn. Only the hub writes it. |
| `$CONSTRUCT_HOME/hub.sock` | The `0600` newline-delimited JSON control socket the CLI, TUI and `peer` tool attach to. |
| the listener | Peers dial a WebSocket address. The default `127.0.0.1:9443` is local only. |

Two commands cover the local side:

```sh
construct hub key      # print the public half of hub.key
construct hub status   # listener, key, socket and one row per peer; works without a running hub
```

`--listen tailscale` binds the tailnet IPv4 on 9443, `--listen tailscale:<port>` picks another port, and `--listen 192.168.1.20:9443` gives a LAN address. Plain `ws://` is normal; `wss://` is for a tunnel that wants TLS. One hub per home is enforced by a lock the kernel drops on process death.

## Keep the hub running after login

Stop any foreground hub first. Use the same Construct home and a binary you intend to keep at its current path.

```sh
construct hub --install --listen tailscale
construct hub status
```

On macOS the LaunchAgent starts when you log in. On Linux the systemd user service starts at login or at boot if you enable lingering with `loginctl enable-linger`. The service uses its own environment. Make sure it can access the configured model and webhook secrets. Installation copies no credentials from your shell.

If the network starts late, status shows the reason and the next retry. The service waits for the requested address and keeps checking Tailscale while listening. When the address changes, update any peers that still dial the old address. A loopback listener can serve a tunnel whose reachability Construct cannot verify. In that case status reports the route as unknown.

| Command | Effect |
|---|---|
| `construct hub stop` | Stops the service and disables automatic startup. |
| `construct hub start` | Enables and starts the installed service. |
| `construct hub --uninstall` | Removes the service and keeps the keys, registry and binary. |

To change the listener or executable, stop the service and reinstall. The service remembers its listener in `$CONSTRUCT_HOME/hub/service.json` and checks that the controller key still matches.

## The peer

A peer is the same binary with the `peer` feature, on the other machine. On first run it creates `$CONSTRUCT_HOME/peer.key`, a static X25519 key, mode `0600`. It dials the hub, runs a Noise IK handshake, then runs a full agent loop locally. The hub sends prompts and receives ACP updates. A lost link is a detach, not a shutdown: the peer keeps its session and running turn and redials with backoff.

Its tools work in `--cwd` or the directory it started in, not on the hub.

## The stamp and the invite

`construct build` appends a stamp to an already-built binary:

```text
[binary][TOML payload][sha256 32B][length 4B][CNSTPEER 8B]
```

The payload carries the `[peer]` values (`url`, `hub_key`, `id`, optional `cwd`, sandbox preset) and a `[config]` table with `llm = "hub"` by default. It carries no secret. The trailer is checked at startup; a truncated or altered stamp is refused before any command runs. A stamped binary with no arguments is `construct peer`, and peer flags such as `--install` work too.

`construct build --invite` mints a single-use token and prints one line:

```sh
CONSTRUCT_JOIN=<token> ./construct-pi
```

The token is 16 random bytes in hex, valid 15 minutes by default, and the registry stores only its SHA-256. It travels inside the encrypted `Hello`, never in a URL. A matching unexpired token pins the peer's key and spends the invite. Later connections need neither token nor approval.

For another target, `--target <triple>` fetches the published `construct-<target>-bare`, checks it against the published `.sha256`, and caches it in `$CONSTRUCT_HOME/cache/release/<version>/`. `--from <path>` stamps a local binary instead.

## What the link guarantees

Both sides prove their static keys in a Noise IK handshake. The peer knows the hub's public key from its stamp. The hub learns the peer's key and accepts it only if that key is pinned for the id, a valid token arrives in `Hello`, or you approve the join. A known id with a different key is closed and its row left untouched.

- **End-to-end encryption and authentication.** Application data is inside Noise, so a tunnel, proxy or LAN observer sees ciphertext.
- **The token is single use.** Checked inside the encrypted channel, hashed at rest, cleared when spent. Expired or wrong tokens are refused; five wrong tokens burn the slot.
- **The peer key is pinned.** The first accepted join fixes the id to one public key. Another key cannot silently take over the id.
- **No inbound port on the peer.** The peer always dials out. The remote firewall needs no rule.

TLS is a transport convenience for tunnels, not the security boundary. With `wss://` the peer still checks the certificate against the system trust store and clock.

## Model proxying

A stamped peer defaults to `llm = "hub"`. It starts a loopback gateway on `127.0.0.1:0` and points every model client at it. Calls travel over the `llm` channel to the hub, which resolves the selector against its own config, reads its own API key, calls the provider and relays status and body back. The peer holds no provider key.

The hub counts requests, prompt and completion tokens and reported cost per peer. `[hub.budget]` or `[hub.budgets.<id>]` caps a peer; a call over the ceiling is refused with `429 budget_exceeded` before it reaches the provider.

```sh
construct hub model pi <provider>/<model>   # this peer's next call
construct hub model pi --clear              # back to the peer's own choice
```

A peer with `llm = "local"` uses its own key and keeps working through a hub outage.

## Sessions and wake lanes

The hub drives one interactive ACP session per peer, plus any wake lanes the peer starts on its own from wake triggers. A prompt is written to the registry before it is sent and carries an idempotency key, so a reconnect or hub restart resends it without running it twice. The turn runs on the peer even if the hub or the command goes away.

```sh
construct hub sessions pi            # the interactive session and any wake lanes
construct hub session pi             # transcript, turn state and open questions
construct hub answer pi once         # answer a permission question
```

The coordinator's `peer` tool can list, send, read status and cancel, but cannot answer, approve, revoke or stamp.

## Revocation

```sh
construct hub revoke pi
```

That marks the key refused. A connected peer is told `Revoke`, deletes `peer.key`, records why in `~/.construct/peer.stopped`, and exits 77 so a service manager does not restart it. A peer that was offline is told the same on its next handshake; it completes the handshake only to receive that verdict. The old key stays refused and the id stays pinned to it, so a copied binary cannot rejoin silently. A new join needs a new invite and a new key.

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
