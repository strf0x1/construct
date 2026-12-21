# 0079 — Headless wakes, multi-session lanes, and a shared QuickJS extension runtime

Status: proposed. 2026-11-28. Part of #391 (#416–#421); aligns #267, #186, #272
and #143. Extends ADR 0026; builds on ADR 0008, 0025, 0029, 0048, 0056, 0064,
0067, 0068, 0071, 0072 and 0075.

## Context

Today construct is a prompt-driven single-session harness. A background job can
wake an idle session at a turn boundary (`agent/wake.rs`, `jobs::Status::wakes`,
ADR 0026), and the coordinator's `peer` tool uses `Kind::Remote` on that same
queue (ADR 0075). Everything beyond that assumes a human or client starts each
turn:

1. **No autonomous wake loop on headless peers.** `construct peer` runs
   `acp::server::serve`, which already holds `sessions: HashMap<String, Session>`
   but only reacts to incoming JSON-RPC lines — it never polls `jobs.ready()` or
   starts a turn on its own.
2. **One session per peer at the hub.** `construct-hub`'s `registry.rs` and
   `remote.rs` persist a single `session`, `turn` and `prompt` per peer and open
   the session lazily on the first hub `session/prompt` (ADR 0071). An
   autonomous wake has nowhere to land without colliding with interactive work
   or stalling it on an unanswered 3 AM permission question.
3. **Single-session assumptions in the journal and proxy.** `journal/browser.rs`
   hides any session with zero user `Submitted` prompts; recovery defers
   unconsumed completions until a human prompts (ADR 0029); `proxy.rs` caps
   in-flight concurrency (`MAX_INFLIGHT = 4`) and counts usage in memory, with
   no per-peer spend or rate cap (ADR 0072).
4. **Three scripting use cases are converging.** `#391` needs programmable
   event filters (running at zero LLM tokens so noisy logs or periodic timers
   only wake a model when a threshold or stateful condition trips), `#267` (Code
   Mode) runs short ad-hoc JS programs over a turn's tools, and `#186` (learned
   script tools) promotes repeated multi-call sequences into named routed tools.
   Building three separate script runners would duplicate sandboxing, host
   bindings and binary weight.

Prior art checked before deciding:

- **OpenCode 2 and Psychoscript (`anomalyco/psychoscript`)**: OpenCode 2
  hot-reloads local plugins, skills and MCP config live at safe boundaries
  without restarting active sessions (`docs/research/plugin-builds-and-reload.md`).
  Psychoscript runs a confined JS-subset bytecode VM with zero ambient OS
  authority (all I/O goes through explicit typed host functions) and
  serializable mid-flight snapshots (~5 KB) for pausing long Code Mode scripts
  across restarts (`docs/research/codemode-other-harnesses.md`).
- **What translates to Rust/construct and what does not**:
  - Steal the **capability-based host bridge** (zero ambient authority) and
    **atomic boundary hot-reload** with last-known-good fallback.
  - Do **not** build a custom resumable JS bytecode VM upfront. Trigger handlers
    (`onEvent(event, ctx)`) finish in milliseconds and keep continuity in a tiny
    persisted per-script SQLite KV store (`ctx.state`), while crashed tool calls
    already follow ADR 0029 (marked interrupted, never auto-replayed).
  - Between `rquickjs` (QuickJS), Starlark, WASM components and sandboxed
    subprocesses: subprocesses assume Python/Node on stripped target boxes and
    make in-process `Catalog` callbacks awkward; WASM requires a compile step
    and heavy runtime; Starlark lacks `async/await` and models write JS best.
    `rquickjs` is already explored in `#267` and stays out of bare/minimal peers
    by living behind a Cargo feature flag.

Constraints:

- `construct-core` stays pure Rust with no `rquickjs`, `notify` or HTTP server
  dependencies, so `lean` and bare stamped peer builds pay zero size or C-build
  cost unless opted in (ADR 0048, 0052, 0064).
- `Event` remains additive-only (ADR 0008); adding a new wake source must not
  require a new `Event` enum variant across journal, ACP, TUI and triage tools.
- One wake authorization choke point stays in place (ADR 0026); untrusted
  payloads are fenced before reaching the model (ADR 0075).
- Dropped peers never open inbound listening ports (ADR 0068, 0070).
- Nothing here starts an ACP contract change (`sprawlcommons-acp`) unless a
  later hub/ACP surface explicitly requires one.

## Decision

### 1. Two-layer wake architecture (one choke point)

- **Instance-level wake bus (`construct-core::wake`).** Core defines the plain
  data types and traits, mirroring `tools::source::ToolSource` (ADR 0056):
  - `WakeEvent`: `id`, `source_kind`, `source_name`, `dedup_key`,
    `occurred_at`, `trust: WakeTrust` (`Trusted` | `Untrusted`), `summary`, and
    structured `data: Value`.
  - `SessionPolicy`: `Fresh` (new session per wake), `Dedicated(String)` (one
    persistent session per named trigger, rehydrated across restarts) or
    `Shared` (the instance's interactive/main session).
  - `WakeSource` (event producer) and `WakeFilter` (optional pre-wake script or
    matcher), composed via `WakeSources` at `crates/construct/src/cli/sources.rs`.
  - `WakeBus` centralizes all cross-cutting behavior so no source reimplements
    it: burst coalescing and debouncing, cooldown and rate limiting,
    deduplication, and `<wake source="…" kind="…" untrusted="…">` fencing with
    closing-tag escaping (matching `jobs::render`).
- **Session-level turn-boundary delivery (`agent/wake.rs`).** Generalize the
  session wake inbox so both `jobs::Status::wakes()` endings and routed
  `WakeEvent`s pass through one delivery choke point: turn-boundary only,
  journaled, and exactly once.

### 2. Additive journal vocabulary and session discovery

- **One generic additive `Event` pair (`event.rs`).** Add `Event::WakeReceived`
  and `Event::WakesDelivered` carrying `kind: String`, `source: String`,
  `untrusted: bool` and `data: Value` (the ADR 0025 `Event::Note` pattern). New
  wake sources add data values, never enum variants.
- **Session origin (`Head.origin`).** Add an optional additive
  `origin: Option<SessionOrigin>` (`interactive` | `wake { source, trigger }`)
  on `Event::Head` (the ADR 0067 `fork_of` pattern).
- **Discovery, recovery and learning.**
  - `journal/browser.rs` surfaces wake-initiated sessions (even with zero
    `Submitted` user prompts) and labels them by origin; `Dedicated` lanes
    locate their existing session by `Head.origin`.
  - Recovery applies a configurable wake TTL/expiry policy on restart so a
    rebooted headless instance does not stampede stale queued ticks.
  - Wake definitions may throttle or disable background learning (`learn/`) so
    routine quiet checks do not churn the learner.

### 3. Multi-session `SessionManager`, standalone CLI and peer parity

- **`SessionManager` (`construct-core`).** Owns active sessions for headless
  hosts, routes wakes according to `SessionPolicy`, enforces a bounded
  concurrent-turn limit, and evicts idle `Agent` instances from memory after an
  idle TTL (transparently rehydrating them from SQLite WAL on the next wake or
  prompt via existing per-session advisory locks, ADR 0029).
- **One schema, two hosts.** Declarative `[[wakes]]` entries in `config.toml`
  (and in a stamped peer's `[config]`, ADR 0073) work identically in:
  - **Standalone headless mode**: `construct watch` (runs `SessionManager` +
    `WakeBus` locally without a hub) plus `construct wake emit` / `construct
    wake list` for debugging and external-script integration.
  - **`construct peer`**: `acp::server::serve` runs over the same
    `SessionManager` + `WakeBus`, so local `[[wakes]]` (and background shell
    jobs) wake sessions autonomously even while `Input::Detached` (ADR 0071).
- **Declarative wakes need no JS engine.** `[[wakes]]` with `match`,
  `coalesce`, `cooldown`, `session` and `prompt` works in builds compiled
  without `script`.

### 4. Shared feature-gated QuickJS runtime (`crates/construct-script/`)

- **Crate and feature flag.** Add `crates/construct-script/`, wired in at the
  composition root behind `--features script` (in `full`, opt-in via
  `--features lean,script`, excluded from bare peer builds by default).
  `construct-core` never depends on `construct-script`.
- **Confined sandbox.** Built on `rquickjs` with zero ambient authority: no
  `fs`, `net`, `process`, `env`, `eval`, dynamic `Function` or OS timers. Host
  config enforces memory ceiling, CPU interrupt timeout, child call limit,
  output byte cap and cancellation propagation.
- **Persisted per-script state.** Each script gets a bounded key-value store
  (`ctx.state`: `get`, `set`, `delete`) backed by SQLite in `$CONSTRUCT_HOME`,
  providing cross-tick and cross-restart state without frozen VM call stacks.
- **One capability-scoped Host Bridge (`ctx`) across all three roles:**
  - **Wake scripts (`#391`, `$CONSTRUCT_HOME/scripts/wakes/`,
    `.construct/scripts/wakes/`):** `export const wake = { on, session,
    cooldown, … }` and `export async function onEvent(event, ctx)`. `ctx`
    exposes `ctx.state`, `ctx.wake({ session?, summary, data, untrusted? })`,
    `ctx.log` and policy-gated read-only `ctx.tools`. Runs at zero LLM tokens;
    an agent turn starts only when `ctx.wake` is called.
  - **Tool scripts (`#186`, `$CONSTRUCT_HOME/scripts/tools/`,
    `.construct/scripts/tools/`):** `export const meta = { name, description,
    schema }` and `export async function run(args, ctx)`. `ctx` exposes
    `ctx.tools` (`list`, `describe`, `call` through `Catalog::call_with` with
    normal `Perms`, sandbox and `parent_call_id` journaling) and optional
    `ctx.state`.
  - **Code Mode (`#267`):** fresh QuickJS context per call using the same
    `ctx.tools` bridge as tool scripts (ADR 0080).

### 5. Atomic boundary hot-reload and trust tiers

- **Boundary swaps only.** Script changes take effect only between turns (for
  tools) or between event firings (for wakes). Active executions finish on the
  snapshot they started with; tool definitions never mutate mid-step.
- **Last-known-good fallback.** A parse or validation error keeps the prior
  working script active and emits a structured `Event::Note` (surfaced in
  CLI/TUI status) instead of crashing the process or dropping active monitors.
- **Trust tiers.**
  - `Operator` scripts (placed in `$CONSTRUCT_HOME/scripts/` or pushed by the
    hub in `#421`) hot-load automatically.
  - `AgentProposed` scripts (written by the learner or an agent tool) and
    persistent agent-created wakes never activate silently: they require
    fixture/dry-run validation and explicit human/hub approval. Ephemeral
    agent-created wakes are session-scoped and die with the process.
- **Shared rule for MCP hot-reload (`#143`).** Reloading MCP servers follows
  the same turn-boundary swap, last-known-good fallback and permission-gate
  contract.

### 6. Hub multi-session peers, webhooks and budget caps

- **Multi-session peers and unsolicited turns (`#418`).** `construct-hub`
  (`registry.rs`, `remote.rs`) supports peer-initiated wake turns alongside
  hub-initiated prompts, tracks multiple session lanes per peer (`construct hub
  sessions <peer>`, `construct hub session <peer> [--session <id>]`), and
  surfaces errors, open permission questions and explicit escalations as
  attention indicators in `construct hub status` and the TUI peer attach view
  without blocking the interactive lane.
- **Hub-terminated webhooks (`#420`).** Authenticated HTTP webhooks (Bearer or
  HMAC-SHA256, strict body and rate limits) terminate at `construct-hub` and
  relay to pinned peers over the encrypted Noise link on a new `Channel::Wake`
  (tag `4` in `construct-peer/src/envelope.rs`, outside `sprawlcommons-acp`,
  matching `Channel::Llm` in ADR 0072). Standalone `construct watch` may expose
  an opt-in `127.0.0.1` loopback listener under the same auth and fencing.
- **Per-peer spend and rate caps (`#418`).** `construct-hub/src/proxy.rs`
  enforces configurable per-peer request-rate, token or USD window budgets
  (answering `429` before going upstream), mirrored by local rate/budget limits
  in `construct-core` for `llm = "local"` peers and standalone `construct watch`.

### 7. Staged implementation slices

1. `#416` — Multi-session headless core, `WakeBus`, generic `Event`,
   `SessionManager`, `construct watch` / `construct wake emit`, `timer` and
   `cli`/`command` sources.
2. `#417` — `crates/construct-script/` (`--features script`), confined QuickJS,
   unified `ctx` Host Bridge, SQLite KV `ctx.state`, and boundary hot-reload.
3. `#418` — `construct-hub` multi-session peers, unsolicited wake turns, TUI
   escalations/lane switching, and per-peer proxy budget caps.
4. `#419` — Feature-gated `file` and `log` watch wake sources (rotation-safe
   cursors, burst coalescing, untrusted fencing).
5. `#420` — Hub-terminated authenticated webhooks over `Channel::Wake`.
6. `#421` — Agent `wake` tool (ephemeral vs. approval-gated persistent) and
   `construct hub script push` live hot-reload to running peers.

## Consequences

- **Easy:** Adding a new wake source is one `WakeSource` implementation (or a
  user `[[wakes]]` entry / `construct wake emit` script) with zero `Event` enum
  churn. Zero-token JS pre-filters keep headless peers cheap and quiet. Code
  Mode (`#267`), learned tools (`#186`) and event scripts (`#391`) share one
  sandbox, one host bridge and one LLM-familiar JS idiom. Bare/lean peer builds
  stay small and C-free when `script` is off.
- **Hard:** `construct-hub`'s `Remote` state machine and TUI peer attach view
  grow from one session per peer to multiple lanes. `rquickjs` introduces a C
  dependency under `--features script` that must stay clean under `cargo deny`
  and Linux/macOS/musl release targets.
- **Ruled out:** Mid-flight JS VM call-stack snapshots across restarts; ambient
  filesystem/network/process access from scripts; silent persistent wake or
  script activation by an agent; inbound webhook ports on dropped peers;
  linking `rquickjs` or `notify` into `construct-core`.
- **Revisit if:** Long-running multi-hour scripts genuinely need mid-flight
  pause/resume across process restarts (beyond `ctx.state` KV + wake events),
  `rquickjs` proves untenable for static musl peer builds (in which case the
  script backend trait can swap to a pure-Rust VM without changing the module
  or host-bridge contract), or an ACP client outside `construct-hub` needs
  multi-session peer lane discovery (which would start in `sprawlcommons-acp`).

## Evidence

- Umbrella and slices: #391, #416, #417, #418, #419, #420, #421.
- Aligned issues: #267 (Code Mode), #186 (learned script tools), #272
  (modularity/plugins), #143 (permission-gated MCP hot-reload).
- Prior art and repo research:
  - `docs/research/codemode-other-harnesses.md` (Droid 1.0, OpenCode 2.x
    `psychoscript`, and construct's QuickJS prototype).
  - `docs/research/plugin-builds-and-reload.md` (Cargo feature splits,
    OpenCode 2 / OpenChamber boundary hot-reload, and learned script tool
    validation).
  - `anomalyco/psychoscript` (confined bytecode VM with zero ambient authority
    and typed host functions).
- Not yet measured: release binary size delta for `--features script`, RSS under
  idle session eviction, and tier-2 Code Mode / learned-tool token savings
  (tracked in `#416`, `#417`, `#267` and `#186`; results will be recorded as
  slices land).

## Slice 2 as built (#417)

The first PR ships the wake-script role only; tool scripts (#186) and Code
Mode (#267) reuse its `sandbox`, `bridge` and `reload` modules later. Choices
made along the way that later slices must keep:

- **No compiler at run time.** QuickJS cannot compile source without its
  `Eval` intrinsic, and with it `eval`, `new Function` and
  `(async () => {}).constructor` can't be blocked from JS. So a script is
  compiled to bytecode in a throwaway context that has `Eval`, and runs from
  that bytecode in a fresh runtime whose context does not
  (`construct-script/src/sandbox.rs`). There is no module loader, so `import`
  fails. Each call gets a new runtime: memory cap, stack cap and a wall-clock
  interrupt (defaults 16 MiB, 512 KiB, 500 ms). Module-level variables never
  survive a call, so `ctx.state` is the only memory.
- **The bridge records; the host acts afterwards.** `ctx.wake` and
  `ctx.state.set` only take effect if `onEvent` returns cleanly. State writes
  commit in one SQLite transaction, so a throw or timeout leaves state as it
  was. A script that fails drops its event (fail closed: it was put there to
  keep noise out).
- **Trust only goes up.** `ctx.wake({ untrusted })` can mark a trusted event
  untrusted, never the reverse.
- **Notes ride the next passed event.** A filter runs before any session
  exists, so a failed reload or failed call becomes a `WakeNote` on the next
  event that script passes (`WakeEvent.notes`, additive and never shown to the
  model), journaled as `Event::Note { class: "script" }` in the session it
  reaches. It is also printed to stderr when it happens. A script that never
  loaded has no next event, so its failure is on stderr only.
- **Operator directory only.** `$CONSTRUCT_HOME/scripts/wakes/` is read;
  a project's `.construct/scripts/` is not, because the agent can write
  there. Reading it waits for the approval flow (#421).
- Limits are crate constants for now; a `[script]` config section comes when
  a second role needs different limits.

## Slice 3, part 1 as built (#418)

Wake lanes at the hub. The TUI's lane switching, `peer status` lane
summaries and the per-peer budget caps follow in later PRs.

- **Learned from turn reports, loaded like any client.** The peer already
  sends its turn notice for every live session to the attached client (and
  all of them again after `initialize`). The hub treats a notice for a
  session that is not its interactive one as a wake lane and `session/load`s
  it, so the transcript and permission questions arrive the usual way.
  Nothing new crosses `sprawlcommons-acp`, and no `Channel` was added.
- **Reload when not loaded here, or on waking from idle.** The peer may evict
  an idle wake session and rehydrate it under the same id, unattached. So a
  lane is loaded again whenever a notice finds it not loaded on this
  attachment, or going from idle to working. A load the peer refuses as
  "already loaded on this connection" counts as loaded.
- **Not persisted.** Lanes live in `Remote` (`construct-hub/src/remote/lanes.rs`)
  and are never written to the registry. A reattach hears every live lane
  again; a lane the peer has dropped stays as the hub last saw it until it
  is pruned (16 per peer, quiet lanes first).
- **Attention is computed, not signalled.** A lane wants a human when it has an
  open question or reports `waiting`, or when its last turn ended in `error`
  or `max_turn_requests` and nobody has opened it since (`construct hub
  session --session` counts as opening it). There is no explicit escalation
  call yet. Routine lanes stay out of `construct hub status`.
- **The interactive session keeps its numbering.** Leaving out `session` in
  `Session`, `Cancel` and `Answer` means the interactive session, as before.
  The one exception is `Answer` without `session`: it counts in the peer-wide
  list `PeerStatus.questions`, which puts the interactive session's
  questions first and then each lane's, each naming its `session`. So the
  TUI's popup answers a wake's question unchanged, and `construct hub
  answer` numbering for the interactive session does not move.
  `SessionView.questions` stays interactive-only, so the coordinator's
  `peer` tool never mistakes a wake's question for its own prompt stopping.
- **Lanes are labelled by session id only.** A turn notice carries no origin,
  and wake deliveries are not ACP updates, so the hub cannot name the
  trigger. Naming it needs an origin in the turn payload (a contract change)
  or wake deliveries mapped to updates. That is left for later.

## Slice 3, part 2 as built (#418)

Wake lanes in the TUI and in the coordinator's `peer` tool. The per-peer
budget caps follow in part 3.

- **Tab steps sessions in the attach view.** `/peer <name>` still opens the
  interactive session; when the peer has lanes, tab and shift-tab step
  through the interactive session and then each lane in the hub's order
  (most recent first), and the title says which one is on screen and where
  it sits (`interactive · online (1/3)`, `wake lane <id> · waiting ! (2/3)`).
  Without lanes, tab stays the composer's. `/peer <name> --lane` lists the
  lanes, and `--lane <part of an id>` opens one. A prompt typed while
  watching a lane still goes to the interactive session.
- **Opening a lane is the TUI asking for it.** The attach view polls
  `Session` with the lane's id, so watching a failed lane clears its error
  flag at the hub, the same as `construct hub session --session`.
- **Attention in the tile, failures in the transcript.** The tile adds a red
  `!N` for lanes that need a human. A lane whose turn failed is also said
  once in the transcript, with the command that opens it, and again only if
  it fails again after clearing. A lane asking a question is not said: the
  popup already shows it (and answers it, part 1). Routine lanes add nothing.
- **`peer status` reports lanes, fenced, and never opens them.** `list`
  counts lanes and those waiting for the user; `status` lists each lane's id,
  state, turn, how it ended and why it needs the user, inside the peer's
  untrusted fence, since every word but the numbers came from the peer. The
  tool reads the interactive session's view, so a status call never clears
  a lane's error flag: only a human opening it does (ADR 0075).

## Slice 3, part 3 as built (#418)

Model budgets, at the hub per peer and in any process for itself.

- **One meter, two places.** `construct_core::budget::Meter` counts calls
  against a `Budget` (`config/budget.rs`: `window`, and any of `requests`,
  `tokens`, `usd`) over a sliding window. The hub keeps one per peer for its
  proxied calls (`construct-hub/src/budget.rs`, against `[hub.budget]` or
  the peer's own `[hub.budgets.<id>]`, which replaces the default whole).
  A process keeps one for every model call it makes when its own
  `[budget]` is set (`llm::Client::stream_body`, set once at startup), which
  covers `llm = "local"` peers and standalone `construct watch`.
- **Counted when let through.** A call counts toward `requests` before it
  goes upstream, and its tokens and cost are added when it ends, so calls in
  flight together all count and a refusal costs no provider call. At the hub
  the budget is asked last, after the pin, body, window and in-flight
  checks, so a call refused for another reason never counts. `usd` only
  sees cost the provider reports.
- **Refused as final.** The hub answers `429` with `retry-after` set to when
  the window frees up and `error.code = "budget_exceeded"`. The engine's
  client already treated `insufficient_quota` as a 429 not to retry; it now
  treats `budget_exceeded` the same, so one refusal ends the turn with the
  hub's words instead of four backoffs. A wake whose turn ends this way is a
  lane needing attention (part 1), so the cap reaches the TUI with no new
  signal.
- **Not persisted.** Meters live in the running hub (or process). A restart
  starts every window afresh, erring towards letting calls through; the hub
  reads `[hub]` once at start, so a changed cap takes a restart.
- **Shown in `construct hub status`.** A capped peer's row prints its use
  (`budget 3/200 requests, 1200/50000 tokens per 1h, 2 refused`), and
  `status --json` carries it as `budget` (`[used, limit]` per ceiling and
  `refused`). An uncapped peer shows nothing. `[budget]` and `[hub]` are
  left out of the serialized config when unset, so an ordinary config hash
  is unchanged.

## Slice 4 as built (#419)

`file` and `log` wake triggers, in `crates/construct-wakes/` behind the
binary's `wakes` feature (in `full`, not `lean` or bare), registered in
`cli/sources.rs` as two `WakeSource`s.

- **Polling, not OS events.** Each trigger looks every `every` (default
  1 s). That needs no dependency (`notify` was the alternative), sees a
  rotation or truncation directly as a changed inode or a shorter file,
  and behaves the same on network and container filesystems, where OS file
  events often never arrive. A scan follows no symlink and stops at 10 000
  files per trigger. Revisit if triggers need to cover trees too large to
  scan each second.
- **The session's read boundary.** Watched paths go through the same
  `sandbox::Policy` as the read tool, checked at start (a refusal fails
  `construct watch` with how to allow it) and again on every scan. Watching
  `/var/log/...` takes `[sandbox] allow_read`, which the session then has too.
- **Folded in the source, bounded.** `debounce` folds a burst into one
  event: for `file`, until the paths are quiet that long (default 500 ms,
  sent anyway after ten windows); for `log`, every match in the window from
  the first one (default 5 s). An event carries counts and at most 50 paths
  per kind of change, or the first and last five lines, each cut to 400
  characters. It is a separate key from the bus's `coalesce`, which would
  otherwise delay a folded event by a second window; `coalesce` and
  `cooldown` still apply on top, as for every kind.
- **Log lines are always untrusted.** `untrusted = false` on a `log`
  trigger is a config error; `file` follows the usual default (untrusted).
  Folded events reach the model inside the `<wake>` fence, so a logged
  `</wake>` cannot close it.
- **Cursor under the home.** A `log` trigger saves the offset after its last
  complete line and the file's inode in
  `$CONSTRUCT_HOME/wakes/cursors/<trigger>.json` after every poll that read
  something. A restart resumes there, so it neither re-alerts nor misses
  what was written while it was down; a first start, or a gap past 4 MiB,
  starts at the end instead of replaying. While running, the open
  descriptor finishes a rotated file before the new one is opened, and a
  file shorter than the read position is read again from the start.
- **Scripts see them like any event.** File and log events pass the same
  `WakeFilter`s, so a wake script (#417) can threshold or correlate them.

## Slice 5 as built (#420)

Webhooks terminated at the hub and relayed to peers as wakes.

- **Off unless asked for.** The hub opens an HTTP port only when `[hub]
  webhooks_listen` names one. Routes are `[hub.webhooks.<name>]`, served at
  `POST /hooks/<name>`, each naming its `peer`, that peer's `wake` trigger
  (`kind = "webhook"`), its `auth` and the *name* of its `secret` (env, then
  keyring). A secret that does not resolve stops the hub from starting.
- **Decided before a peer is touched** (`construct-hub/src/webhook/`): route,
  `POST`, the body read under `max_body` (default 64 KiB, at most 1 MiB) and
  a deadline, the credential (`verify.rs`: Bearer, or HMAC-SHA256 of the
  exact body in `x-hub-signature-256` as GitHub sends it, constant-time),
  `application/json` or `text/plain`, then the route's `rate` per minute
  (core's `budget::Meter`). Missing credential `401`, wrong `403`; neither
  is relayed and the secret is never logged. Auth comes before the rate
  check so unsigned requests cannot use up a sender's rate. hyper's HTTP/1
  server parses requests (already in the tree as reqwest's client), with a
  header deadline, no keep-alive and 32 connections at once.
- **`Channel::Wake`, tag 4** (`construct-peer/src/wake.rs`), outside
  `sprawlcommons-acp` like `llm`. One JSON object per envelope, hub to peer,
  never answered: accepting is the hub's job, what the wake does is the
  peer's. A peer ignores the channel until joined and drops a message it
  cannot read without ending the link.
- **The peer adds nothing new to trust.** `construct peer` feeds each
  relayed webhook into core's `wake::RelaySource` (`kind = "webhook"`), a
  bounded channel (64) that drops past capacity. Events are always untrusted
  (`untrusted = false` is a config error), fenced like any wake, deduplicated
  by the sender's delivery id (`X-GitHub-Delivery`, `Idempotency-Key`), and
  subject to the trigger's cooldown, coalescing and wake scripts. Their model
  calls go through the hub's budget (#418), so a flood of valid webhooks
  cannot spend past it.
- **Offline peers.** `offline = "reject"` (default) answers `503`;
  `"queue"` holds the webhook in memory (`held.rs`, 32 per peer, until
  `queue_ttl`) for a peer the registry knows and has not revoked, and hands
  it to the link when the peer is next attached. Held webhooks die with the
  hub, by design. `construct hub status` shows the webhook address and each
  peer's held count.
- **Standalone loopback listener (#548).** `construct watch` opens a local
  HTTP listener only when `[wake] webhooks_listen` is a loopback address.
  Routes are `[wake.webhooks.<name>]` at `POST /hooks/<name>`, each naming a
  `[[wakes]]` trigger of kind `webhook`, its `auth` and the *name* of its
  `secret`; an unresolved secret or a non-loopback address stops startup.
  `construct-webhook` is the one verification/server implementation (route,
  `POST`, `max_body`, credential, content type, per-minute rate, no
  keep-alive); the hub and standalone watch differ only in their handler
  (peer relay vs. core's `RelaySource` channel, with a full queue answering
  `503`). A `webhook` trigger still fails outside both without a configured
  listener, and a build without the `webhooks` feature refuses to start if
  one is configured.


## Slice 6, part 1 as built (#421)

The agent's `wake` tool. #421 was rescoped (see the issue): this part and
`construct hub script` for wake scripts stand on their own; pushing tool
scripts and approving agent-written scripts wait for the rest of #417.

- **An optional tool crate** (`construct-tools-wake`, the binary's
  `wake-tool` feature, in `full`), in a new `wakes` group the model turns on
  with `enable_tools` like `peers`. It gets the binary's `WakeSources`, so an
  agent's wake runs on the same `timer`, `command`, `file` and `log` sources,
  and is validated by the same `config::validate_wakes`, as a `[[wakes]]`
  entry. `cli` and `webhook` stay the operator's.
- **Ephemeral wakes are jobs.** Each is a running source plus a chain of
  background jobs of the new kind `wake` (`live.rs`): a job ends when the
  source fires, with the events rendered by `wake::render` (fenced, with
  trust fixed by the kind: only a timer is trusted, and the agent cannot
  say otherwise) and hands over to the next job while fires and time are
  left, as a peer watch does. So the job registry's guarantees are the
  wake's: delivery only at a turn boundary and exactly once, cancel never
  wakes, the job limit applies, and nothing survives the process (a resume
  starts no wake). The source runs across the hand-over, so nothing is
  replayed between fires. Limits: 8 wakes a session, at most 50 fires
  (default 5), at most 24 h (default 30 min), `every` at least 5 s for a
  timer or command. `construct run` waits for a wake's job like any other,
  so a run ends when its wakes do.
- **Persistent wakes need a person.** `persistent = true` asks an operation
  question (`wake.persist`, scope = the name) showing the exact `[[wakes]]`
  entry; only a yes appends it to `config.toml` (`permission::add_wake`,
  edited in place, a name already there refused). A headless run has nobody
  to ask and is refused; a peer's question goes to the hub like any other.
  It runs from the next start of `construct watch` or `construct peer`, never
  in the session that asked. `OperationAsk` gained an optional `headline`,
  so the panel says what allowing does instead of the developer tool's
  "host authentication" line. The agent cannot pause or remove a persistent
  wake; `list` shows them as the operator's.
- A fire ends its job with the events in its tail and hands over to the next
  job while fires and time remain; reading those events is `job check` on the
  ended job (or the turn-boundary delivery), so there is no separate
  read-without-ending path.

### Amendment: live wake activation in a running watcher (#548)

When `wake.persist` writes a new `[[wakes]]` entry, the tool asks the local
`wake.sock` for a `reload`; a running `construct watch` re-reads `config.toml`,
starts a source for each new trigger, and adds it to the bus, rail board and
socket trigger list before replying. `construct peer` does not reload live
(its socket answers the request with an error), so there the entry still runs
from its next start.

## Slice 6, part 2 as built (#421)

Operator push of wake scripts to running peers. (Part 1, the agent `wake`
tool, is a separate change; tool scripts and approval of agent-written
scripts wait for #417.)

- **`construct hub script push|list|remove <peer>`.** Wake scripts only: a
  push is named after its file's stem, which must be a plain name (a letter
  or digit, then letters, digits, `-`, `_`; at most 64), and `--kind` takes
  only `wake`. The rule is `construct_peer::script::check_name`, checked by
  the CLI, the hub and the peer; construct-script refuses anything path-like
  on its own as well.
- **`Channel::Script`, tag 5** (`construct-peer/src/script.rs`), outside
  `sprawlcommons-acp` like `llm` and `wake`, but request and reply: the hub
  picks an id per link, the peer answers each request once. A push is only
  done once the peer says whether the script loads, so firing and
  forgetting (as `wake` does) would hide the one answer the operator needs.
  A peer too old to know tag 5 drops the link on it and redials; the
  request then reads as unanswered.
- **The control socket answers later.** A handler may return
  `control::Reply::Later` (a future), awaited without the hub's lock, so a
  peer compiling a script holds up neither the hub nor other clients; the
  hub gives up after 30 s. The control line limit is 1 MiB, room for a
  256 KiB source escaped.
- **Online only.** A peer that is not pinned and connected is refused at
  the hub, never queued: only the peer can say whether a script loads, and
  a queued push could land long after the operator stopped watching.
- **Validated before the disk** (`construct-script/src/push.rs`): the peer
  compiles and dry-runs the source with `wake::load`, the loader hot reload
  uses. A script that fails is never written, so the previous version stays
  live now and after a restart, and the CLI prints the peer's error. One that
  loads is written as a dot-named temp file the reloader ignores, renamed
  into `scripts/wakes/<name>.js`, and reloaded under the filter's lock before
  the push is answered, so the next event runs it. The peer's handler and
  its wake bus share one `WakeScripts` (`cli/sources.rs::Scripts`), so `list`
  reports the filter's own load status: live, or the newest version's error
  and whether an earlier one runs on.
- **No script feature, still an answer.** A peer built without `script`
  answers every request with "wake scripts are not supported in this build".

## Slice 2, tool scripts as built (#417, part 2)

The operator's JS tools, and the `ctx.tools` bridge #186 and #267 build on.
Approval of agent-written scripts (the trust tiers) is the next part.

- **One script, one routed tool.** `$CONSTRUCT_HOME/scripts/tools/<name>.js`
  exports `meta = { description, schema? }` and `run(args, ctx)`; the file
  stem is the tool's name (`meta.name`, if given, must match), `schema` must
  be an object schema (default: no fields). The tools sit in a new `scripts`
  group, offered through `enable_tools` by their names, so a home with no
  scripts sends the same first request as before.
- **Live tools, swapped at a turn's start.** Core gains `tools::LiveTools`, a
  source a crate above core hands the catalog through `ToolSource::live`.
  `Catalog::refresh_live` asks each again when a turn starts (user or wake),
  replacing a source's tools only when its set changed, so an unchanged
  library leaves the request, and the prompt cache, alone. One process-wide
  `ToolScripts` gives each catalog its own view (a generation counter), so
  every session sees an edit. A live tool named like a fixed one, or
  disabled, is left out (a `tools`/`name_clash` note). Reload is
  content-compared with last-known-good, as for wake scripts; a broken edit
  is a `script`/`reload_failed` note in the session that next starts a turn.
- **`ctx.tools.list/describe/call`.** `call(name, args)` returns the tool's
  output text and throws on its error. The script runs on a blocking thread
  and hands each call to the async side, which runs it with
  `Catalog::call_with` under the model's call (`Call::child`): the session's
  own permissions, sandbox and journal. The model's calls now carry the
  catalog (`Call::with_catalog`); a child does not, so a tool run by a tool
  cannot run more, and scripts and `enable_tools` are not callable. Each
  child is one additive `Event::ChildTool` row (`parent`, `id` =
  `<parent>.<n>`, output cut to 2 KiB), never a `tool_start`/`tool_end` of
  its own and never streamed to the UI. The legacy `Permission` event moved
  its fields to `payload::Permission` (same JSON) to keep `event.rs` under
  its ratchet.
- **Limits.** 32 MiB, 5 s of the script's own time (`sandbox::Clock` holds
  the time spent in a child call off the clock), 64 KiB of output, 32 child
  calls a run. A cancelled turn stops the script at its next instruction.
  `ctx.state` is per script (`tools/<name>` keys in the shared store) and
  commits only on a clean return; a child call acts at once.
- **Not built:** read-only `ctx.tools` for wake scripts (a filter runs before
  any session exists; built in #435, below), and `.construct/scripts/` or
  agent-written scripts (approval, next).

## Slice 2, project tool scripts as built (#417, part 3)

The trust tiers for tool scripts: a project's own JS tools, which the agent
writes and only a person activates.

- **The agent proposes, a person approves.** The agent writes
  `.construct/scripts/tools/<name>.js` (under the project root, or the
  working directory outside a repo) with its usual tools, then calls the new
  `script` tool (`propose`, in the `scripts` group, from `ToolScripts`
  itself). `propose` reads the file through the session's sandbox, refuses a
  name the operator already uses, and dry-runs it with the loader hot reload
  uses: a script that does not load is refused and nobody is asked. One that
  loads is an operation question (`script.approve`, scope = the name) showing
  the path and the whole source, so it reaches the TUI, an ACP client or a
  peer's hub; a headless run has nobody to ask and is refused.
- **Approval is a copy, not a mark.** A yes writes the exact source to the
  project's kit, `$CONSTRUCT_HOME/projects/<id>/scripts/tools/<name>.js`
  (temp file, then rename), which the agent cannot write (home is
  protected). That copy is the only thing that runs: editing the project
  file afterwards changes nothing until it is proposed and approved again,
  and nothing has to compare hashes at load time. `remove` deletes the copy
  without asking, since it only takes a capability away; `list` shows the
  operator's scripts and each project script as approved, edited since,
  not approved, or approved with its file gone.
- **Live tools learn the session's project.** `ToolSource::live` gains the
  session's kit (`Catalog::build_session(…, kit)`, `None` outside a
  session), so `ToolScripts` keeps one library per kit beside the
  operator's. A project script runs exactly like an operator one (limits,
  `ctx.tools` under the session's permissions and sandbox, `child_tool`
  rows); its errors name `.construct/scripts/tools/<name>.js` and its
  `ctx.state` lives under `project/<kit>/tools/<name>`, so two projects never
  share state. The operator's script wins a name both have. An approval takes
  effect at the next turn's start, like any edit, because the tool list only
  changes between turns.
- **The first request grows by one offer.** With the `script` feature the
  `scripts` group always has the `script` tool, so `enable_tools` offers
  `scripts (write and run JS tools: script, …)` in every session (+55 bytes
  in the golden snapshots).
- **Not built:** project wake scripts (`.construct/scripts/wakes/`) and the
  learner proposing scripts (#186), which would go through the same
  `propose` path; `construct hub script push --kind tool`.

## Amendment: read-only `ctx.tools` for wake scripts (#435)

What §4 promised the wake role ("policy-gated read-only `ctx.tools`"), so a
filter can take one look at the world before it wakes a session.

- **Same contract as the other roles.** `ctx.tools.list/describe/call` and
  `ctx.tools.<name>(args)` on the bridge tool scripts and code mode use
  (ADR 0080): a promise of the tool's text or declared value, a
  `ToolCallError` on failure. `onEvent` is driven like a tool script's `run`
  (`tool::drive`), so calls started before an `await` run together.
- **Read-only, and only the engine's.** The callable set is the core
  catalog's tools whose `readonly()` is true: `read`, `grep`, `glob` today.
  The shell is not read-only and gets no read-only mode here: a probe that
  needs a command is a `command` source, whose output the filter reads from
  the event. Tool crates (web, history, …) are left out, so a filter fed
  untrusted events cannot reach the network or another project's journal.
  A write tool, the shell or anything else is "no tool to call".
- **Nobody is asked.** A filter runs outside any turn, so its `Ctx` has
  `NoAsk`: a path outside the sandbox, or anything else that would ask, is
  refused (a `ToolCallError` with code `sandbox`), never queued.
- **Where it runs: the watch process's own work dir and sandbox**, not the
  lane's. A filter decides before routing, when a `fresh` or not-yet-started
  lane has no session to borrow from; this is the same cwd and `[sandbox]`
  the `command` source probes with (`SourceCtx`). `construct watch` and
  `construct peer` attach the tools once they have resolved `--cwd`
  (`WakeScripts::set_tools`); with none attached `ctx.tools` lists nothing.
- **Journaled with the wake it decided.** Each call is an `Event::ChildTool`
  whose `parent` is the wake event's id and whose `id` is `<event>.<n>`. The
  rows ride the event (`WakeEvent.looked`, additive, like `notes`) and are
  recorded before its `wake_received` row in the session it reaches. A
  dropped event leaves no row; its `ctx.log` lines still reach stderr. The
  model never sees them.
- **Limits.** 4 calls per script per event (`WAKE_CALLS_MAX`: the bus can
  fire every second) and 5 s of tool time per script per event
  (`WAKE_TOOL_TIME`), after which its calls are cancelled and the script is
  stopped (the event drops with an `event_failed` note). Tool time is held
  off the script's own 500 ms clock, as for tool scripts.

## Amendment: project wake scripts and the `[script]` table (#436)

What §4 left "not built", now built on the trust model project tool scripts
(#433) already set, plus the ceilings the script roles held as constants
until now.

- **The agent proposes a wake filter the same way.** The agent writes
  `.construct/scripts/wakes/<name>.js` with its usual tools, then calls the
  `script` tool (`propose` with `kind: "wake"`). It reads the file through
  the session's sandbox, refuses a name the operator already has, and
  dry-runs it with the wake role's loader: a script that does not load is
  refused and nobody is asked. One that loads is the same operation question
  (`script.approve`, scope `wake:<name>`) showing the path and the whole
  source; a headless run has nobody to ask and is refused. A yes writes the
  exact source to the project's kit,
  `$CONSTRUCT_HOME/projects/<id>/scripts/wakes/<name>.js`, which the agent
  cannot write: approval is a copy, not a mark, so a later edit to the
  project file changes nothing until proposed and approved again. `remove`
  and `list` cover both kinds; the list names a project filter `wake <name>`.
- **What runs it: the project's watch and peer processes.** `construct watch`
  and `construct peer` resolve their working directory to a project and add
  its kit to `WakeScripts` beside the operator's library, refreshed between
  firings like any edit. A project filter runs per event exactly like an
  operator one: same ceilings, same read-only `ctx.tools` (#435), same
  `child_tool` rows. A project script never shadows the operator's name
  (even if the operator's script failed to load); where both handle a
  trigger, the operator's runs and the project's is skipped. Hub-pushed
  wake scripts (#421) remain operator-only (`$CONSTRUCT_HOME/scripts/wakes/`),
  since an operator push already overrides any project script of the same
  name.
- **State is keyed by origin.** `ctx.state` keeps the bare name for an
  operator filter, so state kept before project scripts existed stays the
  operator's, and `project/<kit>/wakes/<name>` for a project's, so two
  projects never share a count. Notes and `event_failed` / `reload_failed`
  rows are keyed the same way; a project filter's status lines and note
  details name `.construct/scripts/wakes/<name>.js`, the file the agent
  wrote.
- **The ceilings become config; the defaults are the constants, so an unset
  `[script]` changes nothing.** One table per role, because what a filter may
  spend between the bus's firings is not what a program inside a turn may
  spend: `[script.wakes]` (16 MB heap, 500 ms, 16 KB back, 4 calls, 5 s of
  tool time), `[script.tools]` (32 MB, 5 s, 64 KB, 32 calls),
  `[script.codemode]` (64 MB, 10 s, 256 KB, 64 calls, 8 at once). Every field
  validates at config load: ceilings at least 1, durations positive.

## Amendment: permission-gated MCP hot reload (#143)

The shared rule in §5 for MCP servers: adding, editing or removing an
`[mcp.<name>]` entry in `config.toml` takes effect at the next turn's start
without restarting the session, and nothing changes mid-step.

- **Read at the boundary, against the layered config.** `Agent::reload_mcp`
  re-reads the `[mcp]` table through `Config::load_mcp` (baked, stamped and
  file layers) when the config file's bytes changed and compares it with the
  last table the session acted on. An unchanged file costs a read and no
  parse. A config file that no longer parses keeps every previous server and
  journals one `Event::Note` (`mcp` / `reload_failed`) per broken text.
- **A person approves every added or changed server.** `Perms::operation`
  asks `mcp.add` (new) or `mcp.reload` (edited), scoped to the server name,
  showing the complete frozen `[mcp.<name>]` entry in its detail; `[permissions]`
  `op:` rules apply and `Always`/`Session`/`Once`/`Deny` follow the existing
  operation policy. A denied or interrupted ask leaves the previous config
  live, and the same rejected entry is not asked again until the table
  changes. A headless run has nobody to ask and refuses. Servers already in
  the config at startup remain operator configuration and load lazily as
  before.
- **Validated by starting before the swap.** An approved added or edited
  server is started and handshaken (initialize, version check, `tools/list`)
  before it is installed; only then are its tools added to the catalog (an
  edit replaces the old tools under the catalog lock). If it fails to start,
  an edit keeps the previous config, connection and tools, a new server stays
  failed with no tools, and the session journals one note; the rail's MCP row
  carries the failure status. A later fix asks and validates again, and its
  tools become callable on the following step.
- **Removal takes capability away without asking.** A server missing from the
  new table is dropped from the manager, its tools leave the catalog, and its
  group leaves the session. Removal is not undoable by the model and needs no
  permission question.

## Amendment: wake-script `session` and `cooldown` metadata (#548)

`export const wake = { on, session?, cooldown? }` is honored rather than
ignored. Both fields validate as the equivalent `[[wakes]]` fields do when the
script loads; an invalid value is a load failure with the usual last-known-good
fallback.

- **`session`** is the default routing policy for events the script passes
  (`fresh`, `dedicated`, `dedicated:<lane>`, or `shared`), parsed against the
  event's trigger when it wakes. A `ctx.wake({ session })` in the script
  overrides it for that event.
- **`cooldown`** is a compact duration (`"10s"`, `"5m"`), enforced per script:
  once the script lets a wake through, a later event it would wake on inside
  the window is dropped. The script still runs and commits its `ctx.state` for
  the suppressed event. It is in-memory, resets on reload, and the trigger's
  own `cooldown` still applies separately in the `WakeBus`.
