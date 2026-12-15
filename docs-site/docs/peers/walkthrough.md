---
title: A real deployment
---

# Connect a Raspberry Pi

Keep your laptop at your desk and let the Pi report on its own filesystem. You’ll need Tailscale on both machines, a 64-bit Linux Pi, and SSH access. The examples assume `ssh pi` reaches the Pi as user `pi`.

Start with just these two machines. Once the Pi shows up in **Ctrl+G**, you can [send it a task](index.md#work-from-the-terminal-ui). The NAS and cloud examples are optional.

## The whole flow

Follow these steps once. The detailed walkthrough below covers the same setup.

**On the laptop: start the hub.**

```sh
tailscale up
construct hub --listen tailscale
```

Leave that terminal open. In a second terminal:

```sh
construct hub status
```

**On the laptop: stamp a binary for the Pi and mint the invite.**

```sh
construct build --name pi --tailscale --cwd /home/pi/work \
  --target aarch64-unknown-linux-musl --invite
```

**From the laptop, copy the binary and start the Pi.**

Replace the token placeholder with the single-use invite. Once the hub shows the Pi online, stop the foreground peer with Ctrl+C before installing the service.

```sh
scp construct-pi pi:/home/pi/construct-pi
ssh pi 'mkdir -p ~/work && chmod +x ~/construct-pi && CONSTRUCT_JOIN=<token> ~/construct-pi'
```

Install the service from the laptop.

```sh
ssh pi '~/construct-pi --install'
ssh pi 'systemctl --user status construct-peer-pi'
```

**On the laptop, check the connection.**

```sh
construct hub status
construct hub prompt pi --wait "How much space is free on the filesystem containing this directory?"
construct hub session pi
```

You should see the Pi online, then its answer and the transcript. You can also [switch to the Pi in the TUI](index.md#work-from-the-terminal-ui). Leave the hub running while you work. The steps below explain the commands you just used.

## Topology

| Machine | Role | Notes |
|---|---|---|
| Laptop | hub | macOS or Linux, on Tailscale, holding the provider keys. Tailnet address `100.101.102.103` in this example. |
| Raspberry Pi 4 | peer `pi` | arm64 Linux, on the same tailnet, reached over ssh as `pi`. |
| NAS | peer `nas` | x86-64 Linux, reached over ssh as `nas`. |
| Cloud box | peer `cloud` | x86-64, not on the tailnet; it reaches the hub through a tunnel. |

Only the laptop accepts connections. Neither peer needs a port forward, public address or inbound firewall rule.

## Step 1: start the hub

`construct hub --listen tailscale` reads `tailscale status --json`. If Tailscale is stopped or logged out it refuses and tells you to run `tailscale up`.

```sh
tailscale up
construct hub --listen tailscale
```

It prints where peers should dial, the public key, and the control socket:

```text
construct hub: peers dial ws://100.101.102.103:9443
construct hub: key 3f1c...
construct hub: control socket /Users/you/.construct/hub.sock
```

This command runs in the foreground. For [automatic startup](index.md#keep-the-hub-running-after-login), stop it and run `construct hub --install --listen tailscale`. Check `construct hub status` for a listening address before stamping the Pi.

The private key is `~/.construct/hub.key`, mode `0600`, created on first use. Back this file up: if you lose it, every peer that pinned the old key must be stamped and joined again.

```sh
construct hub key      # the public half, for a --hub-key override
construct hub status   # listener, key, socket, one row per peer
```

With no peers yet, `status` says `peers: none`. The TUI shows a peers tile with the same rows, including whether a peer is online or away and any open permission question. `/peer pi` opens that peer's session.

## Step 2: stamp the Pi

From the laptop, with the hub running:

```sh
construct build --name pi --tailscale --cwd /home/pi/work \
  --target aarch64-unknown-linux-musl --invite
```

`--cwd` keeps the agent in one work directory. This matters for `--install`: it refuses a binary directory the peer's tools can write to, and `~/.local/bin` sits inside `/home/pi` if the peer works there.

`--tailscale` fills the URL with this machine's tailnet IPv4 and the running hub's port, 9443 unless the hub was started with another one. If the hub is listening only on loopback, `build` warns and the stamped peer cannot connect:

```text
warning: the configured hub listens on loopback; use `--listen tailscale` for remote peers
```

`--target` matters when the build machine's architecture or OS differs from the Pi's. For a Pi 4 from an Apple silicon or x86 laptop, the target differs, so `build` fetches the published arm64 bare binary and checks its published SHA-256 when downloading and again on every use:

```text
construct-aarch64-unknown-linux-musl-bare      # cached under ~/.construct/cache/release/<version>/
```

It prints:

```text
stamped construct-pi (release v0.8.0 construct-aarch64-unknown-linux-musl-bare) as peer pi
  dials ws://100.101.102.103:9443
  hub key 3f1c...
  llm = hub

invite for pi: single use. Copy the binary over, then on the target run:

  CONSTRUCT_JOIN=<token> ./construct-pi
```

The stamped trailer contains the URL, the hub's public key, the peer id, the sandbox preset if any, and a config table with `llm = "hub"`. It contains no token and no API key. The token is 16 random bytes, printed as hex, single use, valid 15 minutes by default. Increase it with `--expires 2h` if the copy is slow.

The NAS is the same command with its target:

```sh
construct build --name nas --tailscale --target x86_64-unknown-linux-musl --invite
scp construct-nas nas:/home/nas/construct-nas
ssh nas 'chmod +x ~/construct-nas && CONSTRUCT_JOIN=<token> ~/construct-nas'
ssh nas '~/construct-nas --install'
```

If you already have a suitable binary on the laptop, skip the release fetch:

```sh
construct build --name nas --tailscale --from ./target/release/construct --invite
```

`--from` takes any compatible construct binary. A stamp already on the source is replaced; a broken stamp is refused.

## Step 3: copy, join, install

Copy the file and run it once with the token. The token is read from `CONSTRUCT_JOIN` or from `--join`; there is no prompt.

```sh
scp construct-pi pi:/home/pi/construct-pi
ssh pi 'mkdir -p ~/work && chmod +x ~/construct-pi && CONSTRUCT_JOIN=<token> ~/construct-pi'
```

The first run creates `~/.construct/peer.key` (mode `0600`), completes the Noise handshake, presents the token inside the encrypted `Hello`, and prints:

```text
peer: joined the hub as pi
```

At that moment the hub pins the peer's public key for the id `pi` and clears the invite. The token is spent. Stop the foreground peer with Ctrl-C; it has work to do as a service.

```sh
ssh pi '~/construct-pi --install'
```

`--install` requires `peer.key`, so it refuses a peer that has not joined. It copies the binary to `~/.local/bin/construct-pi`, outside the agent's workspace, and writes `~/.config/systemd/user/construct-peer-pi.service`. The unit runs `construct-pi peer --require-key` with the stamped URL, key, id and working directory, restarts on any exit except 77, and enables lingering so a user unit starts at boot without a login session.

```sh
ssh pi 'systemctl --user status construct-peer-pi'
ssh pi 'journalctl --user -u construct-peer-pi'
```

On a Mac peer, `--install` writes a launchd job instead. A Mac reached only over ssh needs `sudo ./construct-pi --install --system --user "$USER"` for a LaunchDaemon, because a LaunchAgent needs a login session.

## Step 4: send work and read it

Back on the laptop:

```sh
construct hub status
construct hub prompt pi --wait "what is using the most disk here"
```

`--wait` sends the prompt, polls the session until the turn ends, and prints the transcript. Without `--wait` the command returns at once and tells you to follow with `construct hub session pi`. The turn runs on the Pi even if the hub link drops, and it is not run twice after a reconnect because the prompt carries an idempotency key.

```sh
construct hub session pi      # transcript, turn state, any open question
construct hub sessions pi     # the interactive session plus wake lanes
```

`sessions` lists the interactive session plus wake lanes the peer started on its own. A lane with an open question is marked as needing attention.

## Step 5: answer a question, or switch the model

When the agent asks to write outside its sandbox, the question appears in `construct hub session pi` and in the TUI popup. Answer with one of the options the peer offered:

```sh
construct hub answer pi once
```

Other common options are `session`, `always` and `deny`. Only options the peer offered are accepted. The coordinator's model can read the question but cannot answer it.

```sh
construct hub model pi <provider>/<model>   # the peer's next model call
construct hub model pi                      # show the current override
construct hub model pi --clear              # back to the peer's own choice
```

The selector is resolved in the hub's config, not the peer's. The coordinator's `peer` tool does the same work through the control socket: it can list peers, send a prompt, read status and transcript, and cancel, and it wakes the coordinator when the turn ends or a question blocks it.

## Model proxying

The stamp already sets `llm = "hub"`, so the peer holds no provider key. Confirm that on the Pi:

```sh
ssh pi 'grep -n "^llm" ~/.construct/config.toml || true'
ssh pi 'ls -l ~/.construct'
```

The config may have no `llm` line at all because the stamp supplies it. There should be `peer.key` and normally nothing else; `peer.env` exists only if you deliberately installed local keys. There is no provider key on the Pi, and none in the unit file. At startup the peer says:

```text
peer: model calls go through the hub (llm = "hub")
```

On the hub, `construct hub status` shows the peer's model calls and token counts on its row, for example `llm 14 calls, 18204 in / 3110 out tokens`. A missing host key is answered 403 naming the secret, a budget ceiling is a 429 with `budget_exceeded`, and a dropped link closes the stream so the peer sees an interrupted model call rather than a short answer.

If you want the peer to use its own key instead, set `llm = "local"` in the peer's `~/.construct/config.toml` and give the service a key at install time:

```sh
ssh pi '~/construct-pi --install --env OPENAI_API_KEY'
```

That key then lives on the peer, and revocation no longer cuts its model access.

## A peer outside the network

A cloud box cannot reach a tailnet address. Put a tunnel in front of the hub, but keep the peer dialing out. Noise still runs inside TLS, so the tunnel sees ciphertext.

A quick Cloudflare tunnel needs no account and no domain. The URL changes every run, so it suits a one-off:

```sh
# laptop
construct hub
cloudflared tunnel --url http://127.0.0.1:9443

# laptop, after cloudflared prints the hostname
construct build --name cloud --url wss://<words>.trycloudflare.com \
  --target x86_64-unknown-linux-musl --invite
```

The hub stays on `127.0.0.1:9443`. For a peer that stays, create a named tunnel, route a hostname you own to `http://127.0.0.1:9443`, and stamp `--url wss://peer-hub.example.com`.

Tailscale Funnel does the same without a domain:

```sh
tailscale funnel 9443
construct build --name cloud --url wss://<machine>.<tailnet>.ts.net \
  --target x86_64-unknown-linux-musl --invite
```

In every case the cloud binary dials the public hostname. The cloud box itself accepts no inbound connection, and the hub never has to be exposed directly.

## Optional cleanup: revoke the peer

Only do this when you want to retire the Pi. To reconnect after revocation, you’ll need a fresh invite and key.

```sh
construct hub revoke pi
```

A connected Pi is told `Revoke` over the link. It deletes `~/.construct/peer.key`, writes the reason to `~/.construct/peer.stopped`, and exits 77. The systemd unit does not restart it (`RestartPreventExitStatus=77`). A peer that was offline is told the same on its next handshake: the hub completes the handshake only to deliver the verdict.

Because the id remains pinned to the revoked key and that key stays refused, an old copy of the binary with the old `peer.key` cannot rejoin silently. Rejoining needs a new invite and a new key:

```sh
construct hub invite pi
```

Then run the binary on the Pi with the new token. If `peer.stopped` is present, `--install` clears it when it reinstalls the service.

## Failure modes

- **The hub is on loopback.** `construct hub status` shows `peers dial 127.0.0.1:9443`. Only the laptop can connect. Restart with `construct hub --listen tailscale`; `construct build --tailscale` prints the warning quoted above.
- **Clock skew.** Invite expiry is judged by the hub's clock; `wss://` certificate checks use the peer's clock. A peer hours off can reject a valid certificate. Check both with `date -u` and let NTP settle.
- **The invite expired or was used.** The default lifetime is 15 minutes. A wrong token is refused; five wrong tokens burn the slot. Mint a new one with `construct hub invite pi --expires 2h`. The peer must still have a key or create one on that run.
- **The peer is offline.** `construct hub status` shows `offline` and the last seen time. `construct hub prompt` still writes the prompt to the registry and sends it when the peer reattaches; with `--wait`, the command waits for that.
- **The peer exited 77.** Read `~/.construct/peer.stopped` on the peer. It says whether the hub revoked, refused or denied it, or whether `peer.key` is missing. Fix the cause, join again if needed, then rerun `--install`.
- **Webhooks to an offline peer.** The default `offline = "reject"` returns 503 to the sender, while `offline = "queue"` holds them per peer until its route's TTL, and a full queue returns 503 to the newest request.

Where the logs are:

```sh
ssh pi 'journalctl --user -u construct-peer-pi'   # user unit
ssh pi 'journalctl -u construct-peer-pi'          # system unit
```

The hub logs to the terminal where it runs, or to `journalctl` if you wrapped it in a service. A macOS peer appends to `~/.construct/peer.log`. `construct hub status` is the first place to look for listener, key, peer state and model usage.
