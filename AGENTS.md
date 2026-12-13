# Working on construct

construct is a single-binary agent harness in Rust: an OpenAI-compatible
streaming loop, in-process tools, capped memory and agent-written skills, a
background learning pass, secretspec secrets, and a
full-screen TUI. The engine is the `construct-core` lib
(`crates/construct-core/`); `crates/construct/` is the thin binary that
composes it (ADR 0048). `construct-dev` (in `crates/construct-dev/`) is the tooling that lets you run
and observe it end to end without a model or a terminal.

## Layout

| Path | What |
|---|---|
| `crates/construct/src/cli.rs` | Clap types and subcommand bodies; `main.rs` is only the sandbox-helper exit and `cli::run()`. Logic lives in the lib. |
| `crates/construct-core/src/agent.rs` | The loop: stream, run tools, compact. Nothing routes a turn: the model switches on what it needs with `enable_tools` and reads every skill in the system prompt's index (ADR 0081). Everything observable is an `Event`, journaled as it is emitted. |
| `crates/construct-core/src/compact/` | Fitting history into the window: the planner (stub old tool results, else summarize older rounds), overflow recovery, and the `Cut` the projector replays on resume. Rounds are the unit. See proposal 01. |
| `crates/construct-core/src/event.rs` | The one `Event` type: what the agent emits, what `--json` prints, what a journal row holds. Additive-only. |
| `crates/construct-core/src/journal/` | Per-project SQLite WAL journal (`$CONSTRUCT_HOME/projects/<id>/journal.sqlite`): writer, readers (`since`, `latest`, projector for resume), `sessions export` to the old JSONL shape; `notes.rs` is the `Coalescer` behind `Event::Note` (recovered provider conditions, one row per kind per model call; ADR 0025). See ADR 0008. |
| `crates/construct-core/src/http.rs` | The one `reqwest` constructor and trust policy (#290, #293): `builder()` installs the ring crypto provider and returns a bare `ClientBuilder`; `build()` applies `CONSTRUCT_CA_FILE` as extra roots and turns an empty platform store into an actionable error; static musl builds bake Mozilla roots in as extras. `engine()` adds the construct UA, `loopback()` adds UA + `no_proxy()` for Deck's gateways. Per-site knobs (timeouts, pool idle, redirects, retry) stay at the call site. All reqwest clients come from `construct_core::http`: clippy `disallowed-methods` (`clippy.toml`) makes a raw `Client::new()`/`Client::builder()` anywhere else a build failure. |
| `crates/construct-core/src/llm/` | Streaming `/chat/completions` client (hand-rolled SSE) with two deadlines per call; `message.rs` is `Message` and its wire form (reasoning echoed under the key it streamed in, ADR 0044). `image.rs` is `ImageRef`, an image a tool message carries by reference, and the `user` message the wire adds after a run of tool results to show a `vision` model its images for the last three rounds (ADR 0085); `crates/construct-core/src/blobs.rs` keeps the bytes by SHA-256 in `projects/<id>/blobs/` and swaps them in as `data:` URLs only as a request is sent, after every size was measured. Provider quirks live only in `dialect.rs` (it builds and edits the standard body); `usage.rs` reads every provider's token, cache and cost fields; `discover.rs` asks a provider's server for its models and windows by server kind (fixtures in `crates/construct-core/tests/fixtures/discover/`), `catalog.rs` caches and searches the list, `overlay.rs` lays it under the catalog. |
| `crates/construct-core/src/tools/` | One `impl Tool` per file (shell (wire name `bash`, ADR 0046), read, write, edit, grep, glob, mcp; web, memory, skill, history and job are tool crates, ADR 0064); `source.rs` is `ToolSource`, how a crate above core adds tools (ADR 0056, 0058); `boundary.rs` is `BoundaryHost`, the trait the agent and ACP hold in place of Deck's client; `mod.rs` holds the trait and the `Catalog`, built from `[tools]` config. |
| `crates/construct-deck/` | Tools above the engine (ADR 0056): the coordinator's `deck` tool (`control/`), the Deck-only `developer` tool (`developer/`: registered only when `DECK_GITHUB_URL` is set, ADR 0086), the three boundary tools and Deck's boundary client (`boundary/`), and `DeckTools`, the `ToolSource` the binary registers in `crates/construct/src/cli/sources.rs` when its `deck` feature is on (in `full`, not `lean`; ADR 0064). Its contract test is `tests/deck_control.rs`. |
| `crates/construct-tools-web/` | `web_search` and `web_fetch` (Exa/Brave/Tavily, DuckDuckGo fallback; HTML to markdown with `htmd`) as an optional tool crate (ADR 0064): the `Web` `ToolSource`, registered in `sources.rs` only when the binary's `web` feature is on. Its contract test is `tests/web_source.rs`. |
| `crates/construct-tools-history/` | `recall_result` and read-only `journal_query` over this project's journal (limits in ADR 0009), behind the binary's `history` feature. Its source also names `journal_query` in the sandbox's denials (`ToolSource::policy_tools`), so a build without it never points the model at a missing tool. |
| `crates/construct-tools-jobs/` | The `job` tool (check or cancel a background job), behind the binary's `jobs` feature. Starting and delivering jobs stays in core (`jobs/`, `tools/builtin/shell/job.rs`, `agent/wake.rs`). |
| `crates/construct-tools-peers/` | The coordinator's `peer` tool (#366, ADR 0075): `list`, `send`, `status`, `cancel`, never answer/approve/revoke. It talks to a `Hub` trait (`hub.rs`) the binary implements over the hub's control socket (`crates/construct/src/cli/hub/tool.rs`, behind the `hub` feature), and exists only in a home with a hub key. An async `send` is a core background job of kind `remote` (`watch.rs`) that ends when the hub shows that prompt's idempotency key answered, so the coordinator wakes once (and once per permission question the peer stops on, ending `waiting` and handing over to a new job); a peer's words reach the model fenced as untrusted (`fence.rs`, and `jobs::render` for the wake). Its e2e test is `crates/construct-dev/tests/peer_tool.rs`. |
| `crates/construct-tools-wake/` | The agent's `wake` tool (#421, ADR 0079), behind the binary's `wake-tool` feature (in `full`), in the `wakes` group: `spec.rs` turns arguments into a `[[wakes]]` trigger with the agent's limits and fixed trust; `live.rs` runs an ephemeral wake as a source plus a chain of background jobs of kind `wake` (one ends per fire, with the fenced events, and hands over), so it dies with the process and delivers only at a turn boundary; `persistent = true` asks a `wake.persist` operation question and only a yes appends the entry to `config.toml` (`permission::add_wake`). Its e2e test is `crates/construct-dev/tests/wake_tool.rs`. |
| `crates/construct-tools-memory/`, `crates/construct-tools-skills/` | The `memory` tool, and `skill`/`skill_manage`, behind the binary's `memory` and `skills` features. Their store, library, wire names (`memory::TOOL`, `skills::VIEW_TOOL`, `MANAGE_TOOL`) and the `/<skill>` loader (`skills::Stack::load`) stay in core; the `review`/`curate` learning paths need both crates. |
| `crates/construct-script/` | Wake scripts on a confined QuickJS runtime (#417, ADR 0079), behind the binary's `script` feature (in `full`, not `lean`/bare): `sandbox.rs` compiles a script to bytecode in a context with `Eval` and runs it in a fresh runtime without it (no compiler, loader, `fs`/`net`/env/timers; memory, stack and wall-clock limits); `bridge.rs` is the `ctx` a script gets (`state`, `wake`, `log`), recorded and acted on only after a clean return; `state.rs` the per-script SQLite KV (`$CONSTRUCT_HOME/scripts/state.sqlite`) committed only on success; `reload.rs` the content-compared hot-reload with last-known-good; `wake.rs` `WakeScripts`, the `WakeFilter` over `$CONSTRUCT_HOME/scripts/wakes/*.js` (`export const wake = { on }`, `onEvent(event, ctx)`): a handled event reaches a session only through `ctx.wake`, and a failed reload or call rides the next passed event as `WakeEvent.notes`, journaled as `Event::Note`. Before deciding, a wake script may look with read-only `ctx.tools` (#435, `tool/readonly.rs`, `WakeTools`): the engine's `readonly()` tools only (no shell), in the watch process's cwd and sandbox with nobody to ask, 4 calls and 5 s of tool time per script per event; `construct watch`/`peer` attach them once `--cwd` is resolved (`cli/sources.rs::Scripts::attach_tools`), and each call rides the passed event as `WakeEvent.looked`, journaled as `Event::ChildTool` under the wake's id. Tool scripts (#417 part 2): `tool/` is `ToolScripts`, a `ToolSource` whose `live` view (core's `tools::LiveTools`) turns `$CONSTRUCT_HOME/scripts/tools/<name>.js` (`meta = { description, schema? }`, `run(args, ctx)`) into routed tools in the `scripts` group, swapped only at a turn's start (`Catalog::refresh_live`); `tool/bridge.rs` is `ctx.tools.list/describe/call`, run by the async side (`tool/host.rs`) through `Catalog::call_with` under the model's call (`Call::child`, journaled as `Event::ChildTool`), with `sandbox::Clock` keeping that time off the script's limit. A project's own tool scripts (`.construct/scripts/tools/`, agent-writable) run only as the copy a person approved into its kit (`$CONSTRUCT_HOME/projects/<id>/scripts/tools/`): `tool/propose.rs` is the `script` tool, whose `propose` dry-runs the file and asks a `script.approve` operation question with the whole source; `ToolSource::live` gets the session's kit for this. Project wake scripts are not read. Code mode (#267, ADR 0080): `tool/code.rs` is `codemode { code }`, a program with no file run as the body of an async function on the same `ctx.tools` and `tool/host.rs::serve` a tool script uses (a call returns a promise at once and `tool/inflight.rs` drives the program until its answer, waiting off its clock for each child; `host.rs` runs children like the agent's own calls, read-only together and a write alone in the order asked, at most `PARALLEL_MAX`, and answers only once all have ended; a failure rejects with a `ToolCallError`; a non-zero exit resolves), off unless `[tools.codemode] mode` is `"on"` (beside the other tools) or `"only"` (in place of every tool a program may call: core's `Tool::fronts` hook, so `Catalog::model_definitions` shows `codemode` alone with those tools as TypeScript signatures from `tool/signature.rs`, each returning the type its `Tool::returns` declares (the `Output::value` a program gets in place of the text) or `string`, and `Catalog::call_from_model` refuses a direct call with code `fronted`). Contract tests in `tests/wake_scripts.rs`, `tests/tool_scripts.rs` and `tests/code_mode.rs`, e2e in `crates/construct-dev/tests/script_wakes.rs`, `script_tools.rs` and `code_mode.rs`. |
| `crates/construct-wakes/` | `file` and `log` wake sources (#419, ADR 0079), behind the binary's `wakes` feature (in `full`, not `lean`/bare), registered in `cli/sources.rs`: both poll (`every`, default 1 s) rather than subscribe to OS events. `paths.rs` resolves files, directories and globs through the session's `sandbox::Policy` (a path a session could not read is refused, with the `[sandbox] allow_read` fix); `fold.rs` folds a burst (`debounce`) into one bounded event; `tail.rs` follows one log across truncation and rotation and saves its cursor in `$CONSTRUCT_HOME/wakes/cursors/`, so a restart neither re-alerts nor replays. Log events are always untrusted. Contract tests in `tests/sources.rs`, e2e in `crates/construct-dev/tests/wake_files.rs`. |
| `crates/construct-hub/` | `construct hub` (#360, #361, ADR 0069, 0070), behind the binary's `hub` feature (in `full`, not `lean`/bare): the controller key (`hub.key`), the peer registry (`hub/peers.json`, `registry.rs`: `expected`/`pinned`/`revoked` rows and their transitions), admission (`admit.rs`: every join, anti-spam and key-change rule as a pure function; `pending` exists only while a link is open), invites (`invite.rs`: single-use tokens, only their hash stored), the one-per-home lock (`hub.lock`, also taken by offline `invite`/`revoke`, `offline.rs`), the `0600` JSON-lines control socket (`hub.sock`, `control.rs`, `ops.rs`) TUIs and CLI commands attach to, and the `ws://` listener speaking `construct-peer`'s wire (`server.rs`, `conn.rs`). All inside `$CONSTRUCT_HOME`. Remote sessions (#362, ADR 0071): `remote.rs` is the hub's ACP client for one peer, a pure lines-in/lines-out state machine (`initialize` + `session/load` on every attach, the one unanswered prompt resent with its `idempotencyKey`, kept in the registry row), `view.rs` what `construct hub session` shows; `prompt`/`cancel`/`session`/`answer` are control-socket ops. Wake lanes (#418): `remote/lanes.rs` tracks the sessions a peer starts on its own, learned from its turn reports and `session/load`ed for their transcript and questions (never persisted); `remote/select.rs` picks the session an op's optional `session` names; `construct hub sessions <peer>` lists them, and `status` flags the lanes needing attention. The peer side, `construct peer`, is `construct_peer::join` and `keyfile` (`peer.key`), hosting `acp::server::serve` on the link's `acp` channel; a lost link is `Input::Detached` and a redial, never a cancel. Hub-proxied model calls (#371, ADR 0072): with `llm = "hub"`, `construct peer` points every endpoint at `construct_peer::gateway` (a loopback endpoint with a per-process token) and relays each `/chat/completions` on the link's `llm` channel (`construct_peer::llm`); `proxy.rs` is the credential boundary: it resolves the model, key and dialect from the host's config, relays the provider's bytes back, caps calls per peer and counts their usage. `construct hub model <peer> <selector>` (#390, ADR 0078) is an override kept on the peer's registry row; the proxy applies it first, and `model.rs` refuses a request too big for its window as the provider overflow the peer already recovers from. Per-peer model budgets (#418): `budget.rs` keeps a `construct_core::budget::Meter` per peer against `[hub.budget]` / `[hub.budgets.<id>]`, and the proxy answers a call past it `429 budget_exceeded` before going upstream; a process caps its own calls with `[budget]` (core `budget.rs`, checked in `llm::Client::stream_body`). Webhooks (#420): with `[hub] webhooks_listen` set, `webhook/` serves `POST /hooks/<route>` (hyper HTTP/1), verifies Bearer or HMAC-SHA256 (`webhook/verify.rs`), size, content type and per-route rate before touching a peer, then relays on `construct-peer`'s `Channel::Wake` (`wake.rs`, tag 4) to the route's peer, whose `construct peer` feeds core's `wake::RelaySource` (`kind = "webhook"`, always untrusted); `held.rs` holds webhooks for an offline peer when the route says `offline = "queue"`. E2e in `crates/construct-dev/tests/webhook_wakes.rs`. Pushed wake scripts (#421): `construct hub script push|list|remove <peer>` (`crates/construct/src/cli/hub/script.rs`) are the `script_push`/`script_list`/`script_remove` control ops, which answer later (`control::Reply::Later`) once the peer does; the hub sends each on `construct-peer`'s `Channel::Script` (`script.rs`, tag 5, request and reply by id) to a pinned, connected peer only (never queued), and `construct peer` answers on the wake bus's own `WakeScripts` (`cli/peer/scripts.rs`, `construct_script` `push.rs`): validated with the reloader's loader before anything is written, then written atomically and reloaded. Stamped peer binaries (#363, ADR 0073): `build.rs` is `construct build` (stamp a binary from `--from`, this one, or a checksummed release download cached in `$CONSTRUCT_HOME/cache/release/`; `--sandbox` presets; `--invite`); the trailer format and its fail-closed reader are core's `config/stamp.rs`, whose `[config]` is a layer between baked and file, and a stamped binary run with no arguments is `construct peer` (`cli/stamped.rs`). The Tailscale lane (#364): `tailnet.rs` reads `tailscale status --json` for `construct hub --listen tailscale` and `construct build --tailscale`; the walkthrough is `docs/peer-drop.md`. Its e2e tests are `crates/construct-dev/tests/hub.rs`, `hub_scripts.rs`, `join.rs`, `peer_acp.rs`, `peer_llm.rs`, `peer_wakes.rs` and `stamp.rs`. |
| `crates/construct-core/src/wake/`, `crates/construct-core/src/sessions/`, `crates/construct/src/cli/watch.rs` | Headless wakes (#416, ADR 0079): `WakeEvent` and `SessionPolicy` (`fresh`, `dedicated`, `shared`); `source.rs` is `WakeSource`/`WakeFilter`/`WakeSources`, composed in `cli/sources.rs` like `ToolSources`; `bus.rs` is `WakeBus` (filter, dedup, coalesce, cooldown, TTL; a pure `BusState` under a task); `builtins.rs` the zero-dep `timer`, sandboxed `command` probe and `cli` sources; `socket.rs` the `0600` `wake.sock` behind `construct wake emit|list`; `fence.rs` the `<wake ... untrusted>` message and the TTL-bounded `unconsumed` recovery. Delivery is `agent/wake.rs`, the one turn-boundary choke point jobs use too: `WakeReceived` is journaled on arrival, `WakesDelivered` (carrying the message) at the boundary. `sessions/` is `SessionManager` (lane routing, active-turn cap, idle eviction and rehydration by `Head.origin`) and the `construct watch` loop; `construct peer` routes wakes on its ACP actor instead (`acp/server/wakes.rs`), detached or not. Its e2e test is `crates/construct-dev/tests/wakes.rs`. |
| `crates/construct-core/src/mcp/` | The stdio MCP client: `conn.rs` (one server: spawn under the sandbox, handshake, request multiplexing, ping, progress, cancel), `content.rs` (results as text), `mod.rs` (per-server slots, wire names). Guarantees and gaps in ADR 0011. |
| `crates/construct-core/src/permission/` | Asking the user before a tool goes past the sandbox, and remembering it: `Request`/`Ask`, `Perms` (session grants, `config.toml` edits, protected paths), the shell-output path heuristic. ADR 0016, 0055. |
| `crates/construct-core/src/providers/`, `crates/construct-core/src/endpoint.rs` | Named providers (`mod.rs`: `[providers.<name>]`, built-in presets as data rows; `resolve.rs`: `provider/model` resolution, never from a fetched list) and the `Endpoint` a request goes to, resolved on each call, never stored; a key is chosen only in `endpoint.rs`. ADR 0027. |
| `crates/construct-core/src/home.rs` | Keeps `$CONSTRUCT_HOME` private: created `0700`, an open one tightened once, never loosened; a `.private` marker means hands off. ADR 0021. |
| `crates/construct-core/src/memory.rs`, `crates/construct-core/src/skills.rs` | Capped `§` memory (USER.md, MEMORY.md); skill library with usage stats, archive-only deletes. |
| `crates/construct-core/src/learn/` | Learning gate (Jev or local), observation ledger, recurrence-gated review, curator. Runs detached after a session. `[learn] strategy` picks how a session becomes knowledge: `hybrid` (default, ADR 0022), `skills`, `corrections` (follow-ups and failure/fix pairs as evidence, `evidence.rs`), `playbook` (ACE-style bullets with helpful/harmful counts), or `workflow`. `hybrid` keeps facts and conventions as bullets and procedures as project skills with a pointer bullet, and reflects only when `gate::evidence` finds something; only the strategy in use adds to the prompt. Everything a learner keeps passes `guard.rs`. |
| `crates/construct-core/src/jev.rs` | Every Jev call, all from the learning pass (`[jev]`, ADR 0081): state budget, failure breaker, `jev.log`. |
| `crates/construct-core/src/jobs/` | Background jobs (ADR 0026, #34): the registry (`mod.rs`: ids, limit, cancel, the journal's `job_start`/`job_end`), `command.rs` (a sandboxed shell command as a job body), `info.rs` (`Status::wakes` is the one list of wake sources; the tagged text a completion reaches the model as; `unconsumed` reads the journal for what was never delivered). Delivery is `agent/wake.rs`: only at a turn boundary, exactly once. Jobs die with the process. |
| `crates/construct-core/src/github/` | Host-side `gh` CLI credential broker, loopback Git Smart-HTTP proxy, and sandbox shim (#496, ADR 0086): `[github]` modes (`broker` default, `read-only`, `direct`, `off`), snapshotted repo allowlist, `classify/` read/write/dangerous/refused rules, `shim.rs` (`argv[0] == "gh"` + `CONSTRUCT_GH_BROKER`) reading `--body-file`/`--input` inside the sandbox, `broker.rs` + `exec.rs` running host `gh` in an isolated scratch dir with token redaction, and `git/` rewriting GitHub HTTPS/SSH remotes via `GIT_CONFIG_COUNT` to a per-call loopback proxy that inspects `git-receive-pack` pkt-lines and verifies fast-forward ancestry config-free. E2e in `crates/construct-dev/tests/github_broker.rs` and `git_proxy.rs`. |
| `crates/construct-core/src/sandbox/` | Tool boundary: Landlock (Linux, `landlock.rs`) or a Seatbelt profile (macOS, `seatbelt.rs`, ADR 0028) for shell, via `construct __sandbox`; path checks for file tools (`open.rs`, `beneath.rs`); credential-free env; `memory.rs`: the `[sandbox] memory_max` ceiling on a call's process tree, sampled and enforced by the helper's supervisor (ADR 0061). `supervise.rs`: on Linux that helper is a subreaper, and nothing a shell call starts outlives it; `supervise_macos.rs` kills the shell's process group (a `setsid` escapee is #9). |
| `crates/construct-tui/src/` | ratatui app (`app/` coordinator, `composer/` input & slash palette, `transcript/` blocks & tool output, `worker.rs` agent task), markdown renderer, theme; `transcript/child.rs` lists a tool's child calls (a code-mode program's, a tool script's) under its row from `Event::ChildToolStart` (live) and `Event::ChildTool` (journaled); `picture/` draws a PNG a tool result names (`read` on an image) inline as kitty Unicode placeholders when the environment names a terminal that draws them (`CONSTRUCT_IMAGES=kitty|off`), with a `Shield` that keeps `motion` from recoloring their cells (ADR 0084); `overlays/ask/` is the permission prompt queue and panel, `overlays/picker/` the model picker, `overlays/sessions/` the session browser, `overlays/peers/` the peer tile, JOIN/PEER popup, `/peer` and attach view, polling a `PeerHub` the binary implements over the hub's control socket (`crates/construct/src/cli/hub/tui.rs`; the TUI never names the hub crate, ADR 0074); `motion/` is the tachyonfx effects drawn over a finished frame (the rule's comet, a finished tool's unfurl or shake, an edit's highlighter pass, the permission panel drawing in and dissolving, compaction folding into its notice and the ctx gauge draining, the splash intro), off under `CONSTRUCT_MOTION=off`, which tests and recipes set (ADR 0065). |
| `crates/construct-dev/src/serve/` | Scripted or recording OpenAI-compatible endpoint; `models.rs` is its model list (`models_ms` makes it slow). |
| `crates/construct-dev/src/drive.rs` | Runs any TUI in a pty, answers terminal queries, scripts keystrokes, snapshots the screen. |
| `crates/construct-dev/src/style.rs` | What the screen looks like: styled snapshots, `expect-style`, SVG/PNG frames. |
| `crates/construct-dev/src/xtask.rs`, `arch/` | `cargo xtask check`'s gates; `arch/` checks every crate's module graph and cross-crate edges against `docs/architecture.toml` and the debt counts in `docs/ratchets.toml`. `xtask/affected.rs` + `tests/affected.toml`: which e2e test files a diff reaches, for `check --affected` (ADR 0054). |
| `.agents/skills/verify-construct/`, `docs/feature-map/` | The verification skill (recipes, doctor, drive helper) and the user-POV map of features it proves. |
| `crates/construct-dev/tests/` | End-to-end tests (`e2e.rs`, `jobs.rs`, …) and golden snapshots (`snapshots.rs`): real binary, fresh home, scripted model. `Env::journal()` reads the journal back with plain SQL. `it.rs` is the crate's one test binary and lists every file as a module (`autotests = false`; a file not listed there fails the `docs` gate), so the lib links once, not once per file. |
| `crates/construct-core/tests/` | Contract tests: link the lib and pin one module's promise (e.g. edit tiers). |
| `bench/` | Benchmark against Hermes Agent and opencode; results in `bench/results/`. `journal.py` reads construct's journals (stdlib `sqlite3`) as the old session rows; `journal.py errors --since 7d` reports notes, errors and failed tools by provider and model. |
| `bench/tasks/` | Real-model tasks as directories: `task.toml`, `fixture/`, `check.sh` (see `bench/tasklib.py`). `compact-*` run at a small `window` and are generated by `bench/compact_fixtures.py`; `bench/compaction.py` scores their compaction. `learn-tally` is the learning curriculum: six sessions in one home with planted lessons and a simulated user who corrects them, run by `bench.py curriculum --arm ...` and read with `bench/curriculum.py`. `learn-tally-long` (`--tasks learn-tally-long`) runs ten sessions on the same repo and adds a release procedure, a lesson that goes stale, and a pasted token. |
| `bench/external.py` | Other people's repositories as tasks: an `[external]` task (`ext-*`) replays a merged PR of a public repo, with the tree at the PR's parent as the fixture and the PR's own test files, hidden from the model, as the scorer. Nothing is vendored: a bare mirror in `$BENCH_CACHE/repos` serves both. `external.py oracle` proves a task (base fails, merge passes). |
| `bench/provider.py` | Benchmark upstream credentials: exact-host defaults for OpenRouter and OrcaRouter, explicit file/env/SecretSpec sources elsewhere, and tolerant USD accounting. Only the recording proxy receives real model credentials. |
| `bench/swebench.py` | SWE-bench preparation and official-grading bridge: frozen instance IDs and provenance, public-only agent inputs, patch JSONL export, fresh evaluation IDs, and imported official outcomes. See `docs/swe-bench.md`; the container agent runner and learning sequence are still pending (#236). |
| `bench/swebench_run.py`, `bench/swebench_compare.py` | Run Construct and pinned mini-SWE-agent in official task containers through a shared budget guard. Compare separately graded arms on a frozen sample. See `docs/swe-bench.md`. |
| `bench/triage.py` | Where a session went wrong, without reading it whole: `triage` (one row per session: failed tools, stuck retries, re-reads, repeats, oversized results), `find <kind>` (`session@seq` anchors), `show <session@seq>` (the events around one, output cut to a byte budget). `--home` is a construct home or `bench/results/journals/<result>/`, where `bench.py task` keeps every run's journals; a run's `sessions` field names its session ids. |
| `scripts/workmap/` | The work map: `workmap.py` fetches issues with `gh` and joins them with `docs/architecture.toml`, `docs/adr/` and `docs/feature-map/` (read at `--ref`, default `origin/main`) into `.workmap/graph.json`; `index.html` draws modules, issue dependencies (native GitHub links solid, links inferred from issue text dashed) and a board by stage. With a code graph from `construct-dev code-graph` (the `arch` gate's scan as JSON: every reference between modules with file, line and the items it names) each module also shows who uses it down to file:line, its interface, fan-in/out and the two-way pairs that make cycles; `--no-code` skips it. `--serve` opens it locally. Tested by `bench/test_workmap.py`. |
| `bench/window_sweep.py` | Compaction at several windows without a model (#95): a fixed tool sequence on the `compact-long-fix` fixture against `construct-dev serve --window`, cuts read back from the journal, one row per window and config arm. Deterministic and free; it measures how often the planner cuts, not task success. |
| `bench/menu_size.py`, `bench/menu/` | Does a bigger tool menu change what gets done (#438)? Arms show the same core tools and the same made-up company platform (`menu/world.py`, one MCP server with the tools the `menu-*` tasks need and near-neighbor pairs, described `clear` or `vague`) beside N real MCP distractors (`menu/pool.json`, built from the MCP-Zero dataset by `menu/build_pool.py`, nested by seed), every server in `[tools] initial`, so all from the first request. `menu_size.py run -- --model M` wraps `bench.py task`; `report` checks every request carried the arm's tools and pairs runs against a base arm. The `menu-*` tasks share one fixture and scorer (`menu/score.py`): a random per-run answer in the work dir proves which tool supplied it. |
| `bench/capability/` | Capability retrieval as the catalog grows (#439), offline: groups, real MCP tools, skills and scripts as entries scored in units (what construct switches on). `gen.py` writes the synthetic skills, scripts and requests with a local model and judges them with another family (frozen in `data/`, with a manifest); `evaluate.py` scores field-weighted BM25 (SQLite FTS5), the BM25 shortlist judged by Jev, and a chat model on any OpenAI-compatible endpoint (`llm.py`, OpenRouter by default: arm `llm` sees the whole catalog, `bm25llm` BM25's shortlist; answers cached in `bench/results/capability-llm-cache.jsonl`, so a rate-limited run resumes), tuned on dev families and scored on unseen ones, plus the former router eval's 18 holdout cases as regression fixtures; the router arms it once scored are gone with the router (ADR 0081). |
| `bench/restore_cost.py` | What restoring a long session costs (#246): one `construct acp` process records N scripted turns into one session, then a fresh process restores it (`--resume … run` and ACP `session/load`), timed with peak RSS, per context strategy. Deterministic apart from timing; free. |
| `bench/replay.py`, `bench/convention_lint.py` | The Rust eval: `rust-replay-*` tasks redo merged PRs from this repo's history, scored by the PRs' hidden tests, `cargo xtask check` and a lint of the AGENTS.md conventions; a blind pairwise judge does the rest. See `docs/rust-eval.md`. |

## Run it without a model

```sh
cargo build -p construct -p construct-dev
# a scripted model: steps are text or tool calls (adapted to the harness's tool names)
echo '{"steps":[{"call":"read","args":{"path":"Cargo.toml"}},{"text":"done"}]}' > /tmp/s.json
port=$(scripts/mock.sh /tmp/mock /tmp/s.json)        # requests logged to /tmp/mock/log.jsonl
CONSTRUCT_HOME=/tmp/ch CONSTRUCT_BASE_URL=http://127.0.0.1:$port/v1 OPENAI_API_KEY=x \
  target/debug/construct run --json "read it"         # one JSON event per line
sqlite3 /tmp/ch/projects/*/journal.sqlite 'select seq, type from events'   # the same events, minus stream deltas
```

## Drive the TUI and look at it

```sh
target/debug/construct-dev drive --metrics --env CONSTRUCT_HOME=/tmp/ch \
  --env CONSTRUCT_BASE_URL=http://127.0.0.1:$port/v1 --env OPENAI_API_KEY=x \
  -- target/debug/construct <<'EOF'
wait "ask construct" 3000
type read it
key enter
wait "done" 5000
snap after-turn
EOF
```

Script commands: `wait`, `gone`, `type`, `key` (enter esc tab up down pgup pgdn
ctrl-x alt-enter …), `sleep`, `snap` (`--style` for colors), `expect`,
`expect-style`, `image`, `resize`, `settle`. `--metrics` prints first-output,
first-frame and per-wait timings as JSON. The driver strips `NO_COLOR` from
the child.

## See it yourself: verify UI changes end to end

You can drive and look at the TUI without a human: the `verify-construct`
skill (`.agents/skills/verify-construct/SKILL.md`, linked from
`.claude/skills/`) runs a recipe (scripted model + drive script + `check.sh`)
in a fresh home and keeps evidence under `.verify/evidence/`:

```sh
.agents/skills/verify-construct/scripts/doctor.sh      # OK, or why this build isn't worth driving
.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/permission-prompt
```

The `map` gate in `cargo xtask check` keeps `docs/feature-map/` honest
without running anything: every recipe directory and every `/command` in
`tui/help.rs` must be named by an entry, every recipe and `expect-style`
color an entry names must exist, a `verified` entry records the commit it
was driven at (`verified_at`) and a fingerprint of its dependencies
(`verified_deps`, which the gate prints for you), and each entry has the
sections its status needs. Staleness is by content, so a squash merge keeps
a proof made on the PR branch (ADR 0031). A new recipe or command fails the
gate until its entry is written.

`snap --style` shows colors and attributes as `⟦fg=#7aa2f7 bold⟧text⟦/⟧`,
`expect-style` asserts them, and `image x.png` renders the frame so you can
open it and look. `docs/feature-map/` says what each feature is, how to reach
it and what proves it.

A change to anything a user sees in the TUI (`tui/`, prompts, notices, the
status line) is driven before the PR: run the matching recipe (or write one),
open the image, and put the recipe name, run id and result in the PR. If the
behavior must not regress, encode it as an e2e test as well. Never trust a
recipe that only checks the screen: the scripted model's reply is fixed, so
`check.sh` must read the real tool result or journal row.

## Tests

```sh
cargo xtask check --quick         # while iterating: docs, feature map, arch, fmt, clippy, unit and contract tests of the crates your diff reaches; ends in `ok` or `FAILED <gate>`
cargo xtask check --affected      # what CI runs on a PR: as --quick, plus the e2e test files the diff reaches (tests/affected.toml, ADR 0054)
cargo xtask check                 # the full gate, as CI runs it: also every end-to-end test, the golden snapshots and the bench tests
cargo xtask fix                   # clippy --fix, then cargo fmt
cargo build --release -p construct --no-default-features --features lean   # the small drop build (ADR 0064); `full` is the default
cargo test -p construct-core      # unit and contract tests (edit tiers, learning gate)
cargo test -p construct-dev --test it jobs::       # end-to-end, one file's tests (drop the filter for all of them)
cargo xtask snapshots             # re-record golden snapshots after an intended change
cargo deny check                  # dependency policy in deny.toml (advisories, licenses, duplicates, sources); needs network, so CI runs it as its own job, not in xtask
```

Run `cargo xtask check --quick` as you go, plus the end-to-end tests your
change can reach (filter by file, as above). CI runs `cargo xtask check
--affected` on the PR, which is the gate that blocks a merge, and the full
check on every push to main, so there is no need to run the full check
locally first. `--affected` narrows the e2e suite only through the areas in
`crates/construct-dev/tests/affected.toml`; a path no area names runs every
e2e test. When a new e2e file exercises an area (the TUI, ACP, jobs, …),
add it to that area's `tests`. Read CI's result on the PR and fix forward.
Separate worktrees may run `cargo xtask` concurrently. During the local mbx
trial, ordinary `cargo` commands resolve through mise's mbx wrapper, which
shares a compiler and test CPU/memory budget across builds. xtask resolves
nested Cargo commands through PATH too; it adds no repository-wide lock,
niceness, job cap, or test-thread cap. Keep a separate target per worktree;
do not copy or share another checkout's managed `target` symlink. See
`docs/research/mbx-trial.md` for setup, evidence, and rollback. CI can use plain
Cargo. Timing limits in e2e tests are smoke limits, doubled under
`CONSTRUCT_E2E_SLOW=1` (set in CI).

For the local mbx 1.29.2 trial, invoke the helper as
`cargo run -q -p construct-dev -- check --quick` (or `check`, `fix`,
`snapshots`). mbx bypasses the initial build behind the `cargo xtask` alias
because that alias introduces `--`; the explicit `cargo run` invocation
caches and schedules that build as well as the nested gates. The alias still
works with plain Cargo in CI. Ordinary `cargo build`, `test`, `clippy`, and
`check` commands need no change.
Formatting is `cargo fmt`'s opinion; run
`git config blame.ignoreRevsFile .git-blame-ignore-revs` to skip the
reformat commit in blame.

`crates/construct-dev/tests/snapshots.rs` (snapshot files are `tests/snapshots/it__snapshots__*.snap`) pins what the model sees (the first request for a
plain turn, an indexed skill library, an offered MCP server, and the learning review,
with `bytes` and `n_tools`) and what the user sees (first frame, a finished
turn). A refactor must leave them unchanged. When a change is meant to alter
them, CI's `cargo xtask check` (or a local full one) prints `FAILED snapshots` with a diff: read it, run
`cargo xtask snapshots` to accept, and say so in the PR. Never edit a `.snap`
by hand.

The `arch` gate checks every workspace crate's module graph and the edges
between crates against `docs/architecture.toml` (per-crate tables, ADR 0047),
and the counts in `docs/ratchets.toml` (the non-test line count of each file
over 300 lines, the list of two-way module pairs per crate, and the modules
in each cycle of three or more, ADR 0062) against reality: a count that
grows or a pair or cycle that appears or grows fails, and one that drops or
is cut fails until its baseline is lowered to match.

Prefer adding an e2e scenario over unit tests: assert on what a user or the
model would observe (files, requests sent, screen text). Each test gets a fresh
`CONSTRUCT_HOME` and its own scripted endpoint; read requests back with
`Env::requests()`.

## Verification tiers

Every change needs tier 0, which CI runs on the PR. Anything in the right-hand column also needs the
tier named; post the number either way.

| Tier | Command | Deterministic | Cost | Required for |
|---|---|---|---|---|
| 0 check | `cargo xtask check` (`--quick` locally) | yes | ~30 s warm, no network | every PR (CI) |
| 0 drive | `verify-construct` recipe (`scripts/drive.sh <recipe>`) | yes (scripted model) | ~5 s a recipe, no network | anything a user sees in the TUI: post recipe, run id, PASS/FAIL |
| 1 overhead | `bench.py size frame tools memory` (mock model) | timing noise only | ~5 min, no network | startup, the TUI loop, tool execution, request building |
| 2 behaviour | `bench.py task\|discovery\|loop --model …` (real model) | no | minutes to an hour, costs money | prompts, tool schemas or wording, the skill index, learning, editor |

Tier 1 and 2 results carry a manifest; judge them with `bench.py compare`
(below). A decision they settle gets an ADR in `docs/adr/` (see `docs/README.md`).

## Conventions

1. `main.rs` only parses arguments and hands off. Anything testable lives in
   the lib.
2. Every module starts with a `//!` paragraph: what it is for and the one
   design choice a reader must know.
3. A file is one concern. Soft ceiling 300 non-test lines; the files over
   it today are listed in `docs/ratchets.toml` and may shrink, never grow.
   Split by concern, never by line count.
4. Errors: `anyhow::Result` at the binary and in glue; `Result<T, String>` at
   the tool boundary stays, because that string is prose for the model. Clippy
   (`unwrap_used`, `expect_used`) rejects `unwrap()` and `expect()` outside
   tests; a `Mutex` lock takes `#[expect(clippy::unwrap_used, reason =
   "poisoned lock: ...")]`. Every escape hatch is an `#[expect(..., reason)]`,
   never an `#[allow]` (`allow_attributes`), so it fails once it goes stale.
   Byte-offset string slices are linted too (`string_slice`): use `get(..)`
   or a char-boundary helper.
5. Tool names, group labels and other wire strings are declared once and
   referenced, never retyped as literals in another module.
6. Tests: unit tests inline under `#[cfg(test)]` for pure functions; contract
   tests in `crates/construct-core/tests/` for a module's promise to the rest of the
   harness; e2e in `construct-dev` for what a user or model observes. Prefer
   the highest tier that can observe the behaviour.
7. `cargo xtask check` must pass on the PR (CI runs it; `--quick` is the local
   loop). A refactor PR must also leave the golden request snapshots unchanged.
8. Dependencies: add one only if it removes more code than it adds; no git
   deps. A dependency both crates use is pinned once in
   `[workspace.dependencies]` and taken with `.workspace = true`; one only a
   single crate uses lives in that crate's `Cargo.toml`.
9. Formatting is `cargo fmt`'s opinion, never hand-tuned.
10. A decision that constrains future work gets an ADR (`docs/adr/`); check
    there before changing a settled behaviour.
11. ACP extension names and payloads are a shared contract
    (`strf0x1/sprawlcommons-acp`, pinned by `CONTRACT.lock`); see
    "The ACP extension contract" below.
12. Module boundaries live in `docs/architecture.toml`: a new dependency
    between top-level modules is a one-line `may_use` edit there, so it shows
    in the diff, and a new module needs an entry. Deny rules (`must_not_use`,
    `used_only_by`) must give a `reason`; never widen one to get a change in.

## The ACP extension contract

Construct and Deck's shared ACP wire lives in one private, versioned
repository: `strf0x1/sprawlcommons-acp`. Its `SPEC.md`, `schema/` and
`conformance/matrix.json` are normative; the prose is not vendored here.
`CONTRACT.lock` names the release, and
`crates/construct-core/tests/fixtures/acp-contract/<version>/` holds the vendored
matrix, payload fixtures and schemas.
ADR 0038 records the names; ADR 0040 records the pin.

1. A change to an extension method, `_meta` key, capability flag or payload
   starts in the contract repo, not here. Add the matrix/schema/CHANGELOG
   entry and bump `VERSION` by semver (patch = prose/fixture, minor =
   additive, major = rename/removal or changed meaning).
2. Tag `v<VERSION>` there; here, run `scripts/acp-contract.sh update <version>`
   and extend `crates/construct-core/tests/acp_contract.rs` if the matrix grew.
3. Deck pins the same release in the same wave. Never land a wire change in one
   implementation only.
4. `cargo xtask check`'s `contract` gate fails on a stale vendored copy or a
   hand edit; `scripts/acp-contract.sh verify` is the same check offline.
5. The bare names are removed in contract 2.0.0, one released pair after both
   speak 1.x.

Read `SPEC.md` before changing `crates/construct-core/src/acp/`: its §4 negotiation
table is what `Wire::for_client` must implement.

### Reviewing a contract patch before release
`scripts/acp-contract.sh update <version> <commit>` prepares a candidate pin
from an immutable contract commit, including payload fixtures. Keep candidate
implementation PRs draft until the contract is merged and tagged, then rerun
`update <version>` in both repos and verify that their hashes match. The
release-tag form remains the default; a candidate commit is not a release.

## Rules of thumb

- A tool's wire name appears only in its `impl Tool` (`Shell::NAME` elsewhere),
  except the memory and skill tools, whose names core declares beside their
  store for the learning pass (ADR 0064). Prose that names a tool from a
  tool crate gets the name from `PolicyTools`, which is `None` when the
  build lacks it. Nothing outside `tools/` matches on tool names: the UI uses `Display` and
  `OutputKind`, policy uses `Group` and `readonly()`. A tool not in the
  `Catalog` does not exist; `[tools] disabled` removes one;
  `[tools.web] search` picks the `web_search` backend
  (`CONSTRUCT_TOOLS_WEB_SEARCH` for one run). `construct
  manifest` prints what a build and config run.
- A provider quirk (cache breakpoints, renamed parameters, extra fields) is a
  field on `llm::dialect::Provider` and a few lines in `shape`, never a branch
  in the client or the agent. The `openai` dialect sends only standard fields
  (ADR 0012).
- First frame must not wait on anything: no terminal queries before drawing,
  no secret or network work on the UI path. `CONSTRUCT_TRACE=1` writes startup
  milestones to `$CONSTRUCT_HOME/trace.log`.
- Draw only when something changed, always inside a synchronized update.
- Keep the first request small: core tools, `enable_tools` and the skill index
  (one line per skill); everything else the model switches on itself and it
  stays on (ADR 0005, 0081). Nothing routes a turn.
- Learning must earn its tokens: the gate runs before any LLM review.
- The journal is the record of a run, and `Event` is its only vocabulary.
  Something a scorer, learner or resume needs becomes an `Event` (variant or
  defaulted field, never a rename), not a second log. The journal is not a
  compaction strategy: compaction must be correct with nobody reading it.
- Learning-gate changes: score them with `python3 bench/jev/eval.py` (and
  `--set holdout`) before and after. Phrase nouls strictly ("explicitly
  require ...; answer no if ..."); in a choice put the conservative answer
  first, since Jev favours the first option.
- Tools run sandboxed (`[sandbox] mode = "workspace"`): the working dir, a
  private TMPDIR, system paths and toolchains. If a real tool breaks inside
  it, add the toolchain path to `HOME_RO`/`HOME_RW` in crates/construct-core/src/sandbox/mod.rs and a
  step to the sandbox e2e test, rather than turning the sandbox off.
- MCP servers run under the same helper and policy as shell commands (ADR
  0010). A server that needs more declares it in its `[mcp.<name>]` entry
  (`allow_read`, `allow_write`, `network = false`, `secrets = [...]`, `timeout`); never
  spawn one outside `Policy::spawn`.
- Never point a harness at a real model without the sandbox: an agent with
  nothing to go on searches the disk, and once read the bench key files.
- Benchmarks: `python3 bench/bench.py {size,frame,tools,memory,task}`, then
  `python3 bench/report.py`. Never rebuild `target/release/construct` while a
  bench is running. Every result carries a `manifest` of what produced it.
  Judge a change with `bench.py compare before.json after.json` (a verdict
  per metric, exit 1 on any `worse`), never by eye, and record it with
  `bench.py note "…" result.json`. A new task is a new directory in
  `bench/tasks/` whose `check.sh` scores the work dir, never the transcript;
  `bench.py task --tasks <name>` runs it.
- A/B a construct setting with arms, not by hand: `bench.py task --arm
  auto:'web={search="auto"}' --arm ddg:'web={search="ddg"}' --no-learn
  --tasks …` writes each arm's `[tools]` overlay into its own home,
  interleaves the arms, records each arm's manifest, and `bench.py compare
  result.json --a auto --b ddg` judges them. Edit outcomes (rejections
  by code, recoveries, re-reads) come from the `tool_end` events in the
  project journal (read by `bench/journal.py` as the old `tool` records),
  never from prose.

## Benchmarking against Hermes and opencode

The competitor harnesses aren't vendored — `research/src/` is gitignored. Only
their CLIs are needed, and the bench finds them on `$PATH` (or via `mise
which`, or a `BENCH_HERMES` / `BENCH_OPENCODE` override), so no version is
pinned. To bootstrap from nothing:

```sh
mise use -g pipx:hermes-agent opencode   # the two competitor CLIs
sudo pacman -S bubblewrap                 # or: apt install bubblewrap
cargo build --release -p construct && cargo build -p construct-dev
python3 bench/bench.py task --harness construct hermes opencode --model <id>
```

`preflight()` stops the run up front with an install hint if a requested
harness or `bwrap` is missing. hermes and opencode are always launched inside
bwrap (confined like construct's own Landlock sandbox — see `Sandboxed` in
bench.py); construct is not, because it sandboxes itself. Real-model runs still
need the key files and the proxy — see the security notes above.
