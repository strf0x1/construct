# construct feature map

This directory is the maintained source for the user-facing behavior of construct. Read this file before driving construct, then use the matching feature file as the recipe. Format reference: the `feature-map-format` skill. The driver for every `tui` feature is the `verify-construct` skill (`.agents/skills/verify-construct/`).

## Surfaces

- `tui` — the full-screen interface: `construct` with no arguments in a terminal. Driven in a pty by `construct-dev drive` against a scripted model.
- `cli` — headless subcommands: `construct run "<prompt>"` (add `--json` for one event per line), `construct manifest`, `construct sessions …`, `construct providers …`.

## Baseline preconditions

- Build with `cargo build -p construct -p construct-dev`; `.agents/skills/verify-construct/scripts/doctor.sh` must print `OK` (binaries present, built from HEAD, no newer sources).
- Every run gets its own scratch `CONSTRUCT_HOME`, work directory and `outside/` directory, and its own scripted model endpoint (`scripts/mock.sh`); `.agents/skills/verify-construct/scripts/drive.sh <recipe-dir>` sets all of that up and tears it down.
- With no `config.toml` in the scratch home, the model shown is the default `openrouter/free`, the key is a dummy, and there are no agents, skills or memory.
- The TUI is ready when `ask construct` (the input placeholder) is on screen.
- Never drive an instance that was not started by this verification run, and never use the user's `~/.construct`.

## Driving conventions

- Start every recipe from the baseline state unless its preconditions say otherwise; a recipe's `setup.sh` adds files or `config.toml`.
- Handles are literal screen text (`PERMISSION`, `Allow once`, `ask construct`), key names (`enter`, `down`, `y`), and theme colors from `crates/construct-tui/src/theme.rs` for `expect-style`.
- Actions are drive-script lines (`type`, `key`, `wait`, `expect`, `expect-style`, `snap --style`, `image`), run by `construct-dev drive`.
- Model behavior is fixed by the recipe's `model.json`: one step per model request, in request order.

## Proof and skip reporting

- Evidence goes to `.verify/evidence/<run-id>/<feature-id>/` (gitignored): `transcript.txt`, `requests/` (full request bodies), `requests.jsonl`, `journal.txt`, and any images.
- Capture the user action and the resulting state, not only the final screen: a styled snap or image of the state the user acts on, and of the state after.
- Prove effects from a second view: the tool result in the next request body, `access` rows in `journal.txt`, files in the work dir or `config.toml`.
- Record the feature ID, recipe and run id with every result.
- A `verified` entry lists in `depends:` the source paths its behavior lives in. When one of them, or a recipe it names, changes after `verified_at`, the `map` gate in `cargo xtask check` fails: re-drive the recipe at the commit that changed it and bump `verified_at` in a commit of its own, or set `status: built` (ADR 0023). "Changes" means content: `verified_deps` fingerprints the dependencies at `verified_at`, and the gate prints the value to record (`verified with no verified_deps; at <sha> it is ...`), so a proof made on a PR branch survives the squash merge (ADR 0031).
- Report an unreachable path with the attempted command and the unmet precondition.
- Do not report a skipped entry point as verified through a different path.

## Features

- [Resume saved sessions](./session-browser.md) — browse, name, switch and recover conversations from this directory
- [Deck developer operations](./developer-operations.md) — controlled commit, push, and pull request operations in Deck VM tasks (`DECK_GITHUB_URL`)
- [Permission prompt](./permission-prompt.md) — a tool reaching past the sandbox asks the user: once, for the session, always, or deny
- [Sudo password dialog](./sudo-prompt.md) — host-side `sudo` broker with a bounded, scrollable, anti-spoofing masked password dialog (`-k`, no keystore, no history)
- [Sandbox fallback](./sandbox-fallback.md) — a machine that can't sandbox commands (no Landlock): `[sandbox] fallback` asks, runs without one, or refuses, and the splash and status line say so
- [Editing construct's settings](./config-edit.md) — the agent edits `config.toml` with `edit`; inert settings apply, widening ones ask with the diff (secrets in bold), locked ones are refused
- [Permission modes and command gating](./permission-mode.md) — `/mode` and `--mode` (`default`/`auto`/`strict`), deterministic `[permissions]` rules, `Request::Command` gating, and status-line badge
- [Background jobs](./background-jobs.md) — a shell command runs in the background; its ending wakes the agent, a cancel never does
- [Agent wakes](./agent-wakes.md) — the `wake` tool: timers, commands, files or logs that start a turn when they fire; persistent ones only with the user's yes
- [Queued messages](./turn-queue.md) — a message typed while a turn runs waits and runs next; the TUI settles when the queue empties
- [Interrupt and quit](./interrupt-quit.md) — `esc` or ctrl-c interrupts a turn; idle ctrl-c arms quit for two seconds
- [A program's calls under its row](./codemode-children.md) — with code mode on, a `codemode` program's tool calls are listed under it as they run; ctrl+o lists all
- [Activity line](./activity-line.md) — the line above the prompt: starting, thinking, writing, running a tool, the timer and chars/s
- [Motion: comet and unfurl](./tool-motion.md) — a comet laps the rule while a turn runs; a finished tool's output unfurls; `CONSTRUCT_MOTION=off` stills it
- [Motion: permission panel and outcomes](./panel-motion.md) — the panel draws its border as it arrives and dissolves once answered; a failed tool shakes
- [Reviewing edits](./edit-view.md) — click an edit or the totals to see numbered hunks with syntax colors and context
- [Session diff popout](./diff-popout.md) — `/diff` or `Alt+D` pops out a scrollable colorized diff of every file edited this session
- [Motion: diff highlighter and compaction](./diff-compact-motion.md) — a finished edit's diff gets a highlighter pass; a compaction folds the transcript into its notice and drains the gauge
- [Motion: splash intro](./splash-motion.md) — the classic logo: a luminous beam traces it in, a sheen follows, and the rest of the splash cascades in after it
- [Splash logos](./splash-logos.md) — the splash rotates its logo per launch (`CONSTRUCT_SPLASH` pins one): keystone drops in and is sliced away by the first message, assembly's dots converge, the cube turns in as a wireframe; under each, the tagline turns from its claim into what this home has learned
- [Motion: peers tile, popup and attach view](./peer-motion.md) — peer tile beam-ins, reactions and orbital working beacon; JOIN/PEER popup border draw and confirm-pop dissolve; attach tune-in, scroll fade and tune-out ghost
- [Slash commands](./slash-commands.md) — `/help`, `/skills`, `/model`, `/memory`, `/learn`, `/new`, `/quit`, `/<skill>`, and the `/` palette
- [Providers](./providers.md) — named endpoints with their own url, key and models; `provider/model` selection; `construct providers [test <name>]`
- [First-run setup](./setup.md) — `/setup` probes local servers and adds a provider in place, usable without a restart
- [Model picker](./model-picker.md) — `/model` opens the catalog: search, limits beside the list, switch
- [System prompt view](./system-prompt.md) — `/prompt` and `construct prompt` show the system prompt in labelled, colored sections, with sizes and what is left out
- [Session files](./files.md) — `/files` lists files created or edited this session; read them with markdown/code rendering or open them in your editor
- [Reasoning effort](./reasoning-effort.md) — `/effort` sets this session's reasoning level; the journal keeps it across resume
- [Reasoning visibility](./reasoning-visibility.md) — `[tui] reasoning`, `alt-t` and `/thinking` hide or show the model's thought; the journal keeps it either way
- [Scroll and copy](./scroll-copy.md) — wheel and keys scroll the transcript; `/copy` puts the last reply on the clipboard
- [Prompt composer](./composer.md) — the prompt wraps, caps its height, scrolls with the wheel and keeps the chrome on short terminals
- [Paste blocks and images](./paste-blocks.md) — a large paste or clipboard image becomes a numbered palette block, expands with its number in prompt order
- [Status line](./status-line.md) — the bottom row: model, cumulative in/out/cache, cost, context use, session id
- [Workspace branch](./workspace.md) — the git branch centered on the status line between the model and billing
- [Peers in the TUI](./peers.md) — the peer tile, approving a join by its code, answering a peer's permission question, `/peer`
- [Peer sudo password dialog](./peer-sudo.md) — a peer's `sudo` opens a masked local TUI prompt; the password crosses the encrypted secret channel and is never stored
- [Ambient right-side rail](./ambient-rail.md) — wide-terminal peers, MCP servers and active wakes/scripts with no background fill, `/rail` toggle
- [Long text wraps](./long-text.md) — long table cells and the permission panel's path, command and tool call wrap instead of ending in `…`
