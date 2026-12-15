# Dropping a peer on another machine

A peer is a construct binary on another box that dials your hub, runs an
agent there, and takes its prompts from you. This page is the first real
drop: Tailscale or a LAN first, a Cloudflare Tunnel when the box is outside
your network. The design is in ADR 0068 (the wire), 0070 (joining), 0071
(sessions), 0072 (model calls through the hub) and 0073 (stamped binaries).

No lane needs a TLS certificate for security: the link is Noise IK end to
end, with the hub's key stamped into the peer and the peer's key pinned on
first join. TLS (`wss://`) is only there when something in the middle, like
a tunnel, wants it.

## Tailscale or LAN (the homelab lane)

Both machines on one tailnet (or one LAN). On the machine that holds your
API keys:

**1. Run the hub on the tailnet address.**

```sh
construct hub --listen tailscale          # this machine's tailnet IP, port 9443
```

`tailscale:<port>` picks another port. On a LAN give the address yourself:
`--listen 192.168.1.20:9443`. `--listen 0.0.0.0:9443` listens everywhere,
which is rarely what you want on a laptop.

For an unattended hub, replace the foreground command with
`construct hub --install --listen tailscale`. See [managed startup](#managed-startup)
below. Check `construct hub status` for the bound address before stamping.

**2. Stamp a binary for the peer and invite it.**

```sh
construct build --name nas --tailscale --target x86_64-unknown-linux-musl --invite
```

`--tailscale` fills `--url ws://<this machine's tailnet IP>:<the running
hub's port>`; on a LAN pass `--url ws://192.168.1.20:9443` instead. A
`--target` other than this machine's downloads the published bare binary
for this version (`construct-<target>-bare`, checked against its SHA-256 and
cached in `$CONSTRUCT_HOME/cache/release/`); `aarch64-unknown-linux-musl` for
a Raspberry Pi or an ARM box. The stamp carries the hub's URL and public key,
the peer id and `llm = "hub"`, so the peer needs no API key. Add `--sandbox
readonly-host` for a box you only want to look at (it reads `/etc`,
`/var/log`, … and asks before any write). It prints:

```
invite for nas: single use. Copy the binary over, then on the target run:

  CONSTRUCT_JOIN=… ./construct-nas
```

**3. Copy it over and run it.**

```sh
scp construct-nas nas:
ssh nas 'CONSTRUCT_JOIN=… ./construct-nas'
```

The stamped binary with no arguments is `construct peer`. It pins the hub's
key, the hub pins its key, and the token is spent. From then on it rejoins
without one.

**4. Keep it running across reboots and crashes** (Linux systemd, #367;
macOS launchd, #389):

```sh
ssh nas './construct-nas --install'                              # a user unit
ssh nas 'sudo ./construct-nas --install --system --user "$USER"' # a system unit run as you, from boot
```

`--install` works on a peer that has joined. It copies the binary to
`~/.local/bin` (`/usr/local/bin` with `--system`), outside the peer's
workspace, so its own tools cannot overwrite it, and writes
`construct-peer-nas.service` with `Restart=always`. A user unit starts at
boot only with lingering, which `--install` turns on (`loginctl
enable-linger`). The unit holds no secret: with `llm = "hub"` there is
none on the box. A peer with `llm = "local"` passes `--env OPENAI_API_KEY`
(repeatable) to copy keys into a `0600` `peer.env` the unit reads.

The unit runs the peer with `--require-key` and restarts it after any exit
but 77 (`RestartPreventExitStatus=77`). The peer exits 77 only when
restarting cannot help: the hub revoked it (it deletes `peer.key` first,
even when the revocation happened while it was down), refused or denied it,
or `peer.key` is gone (it needs a new join and never makes a key on its
own). A hub that is down at boot is redialled until it comes up. A crash
mid-turn is never re-run: the hub reattaches, resends its prompt, and gets
`cancelled`. `./construct-nas --uninstall` stops and removes the unit; the
binary, the key and the home stay. Every exit 77 also leaves its reason in
`~/.construct/peer.stopped`. Once the peer has joined again, run
`--install` again to start the service again.

`--system` alone runs the peer as root. `--system --user <name>` runs it
as that account instead (`User=`/`Group=`), using that account's own
`~/.construct` (where it joined) unless `CONSTRUCT_HOME` says otherwise.
The home is handed to the account, `0700`, with `peer.key` `0600`. The
binary stays in root-owned `/usr/local/bin`, where the peer cannot
overwrite it.

```sh
ssh nas 'systemctl --user status construct-peer-nas'
ssh nas 'journalctl --user -u construct-peer-nas'
```

On a Mac, `--install` writes a launchd job, `construct.peer.nas.plist`,
instead. Without `--system` it is a LaunchAgent in `~/Library/LaunchAgents`,
which runs while you are logged in. A Mac reached only over ssh has no
login session, so use `sudo ./construct-nas --install --system --user
"$USER"` for a LaunchDaemon in `/Library/LaunchDaemons` that starts at boot.
launchd restarts the peer after every exit until `peer.stopped` appears.
It cannot read exit codes, so this file is how it learns about exit 77. The
peer's output goes to `~/.construct/peer.log`. `--env` keys are kept in a
`0600` `peer.env` that the job sources, never in the plist.

```sh
ssh mac 'launchctl print gui/$(id -u)/construct.peer.nas'   # or system/construct.peer.nas
ssh mac 'tail -f ~/.construct/peer.log'
```

Then, on the hub machine:

```sh
construct hub status                      # nas  pinned  online
construct hub prompt nas --wait what is using the most disk here
construct hub session nas                 # the transcript, and any question it is asking
construct hub answer nas once             # answer a permission question
construct hub model nas openrouter/vendor/small   # its next model call uses this; --clear goes back
construct hub revoke nas                  # the peer deletes its key and stops
```

## Managed startup

Stop an existing foreground hub before installing. Use the executable you
plan to keep and the same `CONSTRUCT_HOME` the peers joined.

```sh
construct hub --install --listen tailscale
construct hub status
```

Use `construct hub stop` to disable automatic startup and stop the service.
`construct hub start` re-enables it. `construct hub --uninstall` removes
the job and keeps the key and registry.

macOS runs the service at login via a LaunchAgent. Linux
uses a systemd user unit. For boot before login on Linux, enable lingering
for the user with `loginctl enable-linger`. Installation leaves this choice
to you. Provide model and webhook secrets through the user service's
environment or configured secret store. The installer copies no shell
credentials. The macOS job writes stderr to `$CONSTRUCT_HOME/hub.log`.
On Linux, use `journalctl --user -u 'construct-hub-*'`.

The managed hub retains the selector and port, even when the service
manager's environment differs from your shell. To change them or move the
executable, stop the service and reinstall. Choose a fixed port. The first
install defaults to loopback unless `--listen` or `CONSTRUCT_HUB_LISTEN`
selects another address. A missing controller key needs the original backup.

### Reboot check

1. Use an isolated test home with an installed hub and a pinned peer on
   another machine. Confirm a prompt finished. Record the peer session ID,
   controller public key, peer key and expected address from `hub status --json`.
2. Reboot the test host while the peer stays up. For a login service, sign
   in. Leave the provider offline initially. Before opening a TUI, check
   `construct hub status`. Expect a running process, a waiting listener,
   a reason and a scheduled retry. Check the peer still has its key.
3. Bring the provider online. Record service start, listener readiness and
   peer reattachment times. Confirm the same keys, session and a new
   successful prompt without an invitation. Check the previous action ran
   once. Confirm a revoked test peer remains revoked.
4. Stop the hub deliberately. Check it stays stopped across login, then
   run `construct hub start` and confirm the peer returns.

## Outside your network: a Cloudflare Tunnel

For a box that is not on your tailnet and cannot reach your LAN, put a
tunnel in front of the hub. The hub keeps listening on loopback; the tunnel
terminates TLS and the peer dials `wss://`. Noise still runs inside, so the
tunnel sees only ciphertext.

**A quick tunnel** (no account, no domain; the URL changes every run, so
it suits a one-off rescue):

```sh
construct hub                                          # loopback, 127.0.0.1:9443
cloudflared tunnel --url http://127.0.0.1:9443         # prints https://<words>.trycloudflare.com
construct build --name rescue --url wss://<words>.trycloudflare.com \
  --target x86_64-unknown-linux-musl --invite
```

**A named tunnel** for a peer that stays: create one with
`cloudflared tunnel create`, route a hostname you own to
`http://127.0.0.1:9443`, and stamp `--url wss://peer-hub.example.com`.
**Tailscale Funnel** does the same with no domain:
`tailscale funnel 9443` publishes `https://<machine>.<tailnet>.ts.net`, and
the peer dials `wss://<machine>.<tailnet>.ts.net`.

Anything that forwards WebSockets works: the hub does not check the path or
the `Host` header.

## Idle links, sleep and wake

Both ends send an encrypted ping every 25 s and drop the link when one goes
unanswered for 10 s, so a link through a NAT or tunnel does not go quiet. A
joined peer never exits on a lost link: it redials with backoff (up to 15 s
between tries), keeps its sessions and running turns, and the hub reattaches
with `session/load`. A prompt the hub sent but never saw answered is resent
with its idempotency key, so it runs once. When the hub's laptop sleeps,
the peer notices within about 35 s, keeps trying, and is back within one
backoff step of the hub waking.

## Capping what a peer spends

A peer with `llm = "hub"` spends the host's model key, so the host can cap it.
In the host's `config.toml`:

```toml
[hub.budget]            # every peer, unless it has its own table
window = "1h"           # sliding window: "10m", "1h", "1d"
requests = 200          # model calls started in the window
tokens = 2000000        # prompt + completion tokens the provider reported
usd = 5.0               # cost the provider reported; calls with none count 0

[hub.budgets.old-pc]    # replaces [hub.budget] for old-pc, whole
requests = 20
```

A call past a ceiling is answered `429` with code `budget_exceeded` before
anything goes upstream; the peer does not retry it, and its turn ends with
an error naming the ceiling, which shows up as a wake lane needing attention
when a wake made the call. `construct hub status` prints each capped peer's
use, e.g. `budget 20/20 requests per 1h, 3 refused`. The window lives in the
running hub: restarting the hub (which also rereads the config) starts it
afresh. A peer that calls its own provider (`llm = "local"`), or a
`construct watch` on any machine, can cap itself the same way with a
top-level `[budget]` table.

## Waking a peer from a webhook

The hub can take webhooks (GitHub, CI, alerting) and relay them to a peer
over its link, so the peer never opens a port. On the host:

```toml
[hub]
webhooks_listen = "127.0.0.1:9444"   # put a tunnel or proxy in front for the internet

[hub.webhooks.ci]                    # POST /hooks/ci
peer = "old-pc"
wake = "ci"                          # old-pc's [[wakes]] trigger
secret = "CI_HOOK"                   # a name: `construct secrets set CI_HOOK`, or env
# auth = "bearer"                    # default "hmac-sha256" (GitHub's X-Hub-Signature-256)
# offline = "queue"                  # default "reject" (503) while old-pc is offline
```

On the peer:

```toml
[[wakes]]
name = "ci"
kind = "webhook"
cooldown = "10m"
prompt = "A CI run finished; look at what failed."
```

Unsigned or wrongly signed requests get `401`/`403` and never reach the
peer. What does reach it is untrusted and fenced, follows the trigger's
cooldown, and its model calls count against the peer's `[hub.budget]`.
`construct hub status` prints the webhook address.

## When it does not connect

- `construct hub status` says where the hub listens. `127.0.0.1` means only
  this machine can reach it; restart it with `--listen tailscale`.
- On macOS the firewall may ask to allow incoming connections for
  `construct` the first time it listens on a non-loopback address.
- `Tailscale is NeedsLogin` (or `Stopped`): run `tailscale up`. Without the
  `tailscale` CLI, give `--listen` and `--url` yourself.
- The peer says the hub refused or denied it: the token expired (15 minutes
  by default; `--expires 2h`), was used already, or the id is wrong. Run
  `construct hub invite <id>` for a new one.
- A stamped binary that will not start and names its stamp was cut or
  changed in transit; copy it again (ADR 0073).
