# Working on construct

construct is a single-binary agent harness in Rust: an OpenAI-compatible
streaming loop, in-process tools, capped memory and agent-written skills, a
background learning pass, secretspec secrets, and a
full-screen TUI. The engine is the `construct-core` lib
(`crates/construct-core/`); `crates/construct/` is the thin binary that
composes it (ADR 0048). `construct-dev` (in `crates/construct-dev/`) is the tooling that lets you run
and observe it end to end without a model or a terminal.
`construct-tui` is the TUI; the other `crates/construct-*` crates are optional
features of the binary (ADR 0056, 0064).

To find code, use glob and grep: every crate and module opens with a `//!`
paragraph saying what it is for, `docs/architecture.toml` lists every module
and what it may use, and `docs/adr/` records the decisions.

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
- Keep the first request complete by default: the default `all` tool surface is
  materialized before request one with the skill index and without
  `enable_tools` on the wire, cached across requests until an explicit
  turn-boundary reload (MCP or live scripts) mutates the catalog. Explicit
  custom `[tools] initial` lists retain lazy growth for experiments; no route
  ever decides a turn (ADR 0005, 0081, 0104).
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

## Tests

```sh
cargo xtask check --quick         # while iterating: docs, map, arch, fmt, clippy, unit and contract tests of the crates your diff reaches; ends in `ok` or `FAILED <gate>`
cargo xtask check --affected      # what CI runs on a PR: --quick plus the e2e files the diff reaches (ADR 0054)
cargo xtask check                 # the full gate CI runs on main: every e2e test, golden snapshots, bench tests
cargo xtask fix                   # clippy --fix, then cargo fmt
cargo xtask snapshots             # re-record golden snapshots after an intended change
cargo test -p construct-dev --test it jobs::   # one e2e file's tests
cargo build --release -p construct --no-default-features --features lean   # the small drop build (ADR 0064)
```

Run `check --quick` as you go, plus the e2e tests your change can reach.
`--affected` on the PR is the gate that blocks a merge, so there is no need to
run the full check locally. It picks e2e files through the areas in
`crates/construct-dev/tests/affected.toml` (a path no area names runs them
all); when a new e2e file exercises an area, add it to that area's `tests`.
Read CI's result on the PR and fix forward. E2e timing limits are smoke
limits, doubled under `CONSTRUCT_E2E_SLOW=1` (set in CI).

Prefer an e2e scenario over unit tests: assert on what a user or the model
would observe (files, requests sent, screen text). Each test gets a fresh
`CONSTRUCT_HOME` and its own scripted endpoint; read requests back with
`Env::requests()` and the journal with `Env::journal()` (plain SQL). A
crate's `tests/it.rs` is its one test binary (`autotests = false`): a new
test file is a `mod` line there, or the `docs` gate fails.

Golden snapshots (`crates/construct-dev/tests/snapshots.rs`) pin what the
model sees (first request, skill index, an MCP server, the learning review)
and what the user sees (first frame, a finished turn). A refactor must leave
them unchanged. When a change means to alter them, the full check prints
`FAILED snapshots` with a diff: read it, run `cargo xtask snapshots`, and say
so in the PR. Never edit a `.snap` by hand.

The `arch` gate checks module graphs against `docs/architecture.toml` and
debt counts against `docs/ratchets.toml` (ADR 0047, 0062). A count that grows
fails, and so does one that drops until you lower its baseline to match.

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

- Benchmarks: `python3 bench/bench.py {size,frame,tools,memory,task}`, then
  `python3 bench/report.py`. Never rebuild `target/release/construct` while a
  bench is running. Every result carries a `manifest` of what produced it.
  Judge a change with `bench.py compare before.json after.json` (a verdict
  per metric, exit 1 on any `worse`), never by eye, and record it with
  `bench.py note "…" result.json`. A new task is a new directory in
  `bench/tasks/` whose `check.sh` scores the work dir, never the transcript;
  `bench.py task --tasks <name>` runs it.
- Which window a harness really needs: `bench/context_sweep.py demand` reads an
  uncapped run's peak prompts, `run` sweeps windows against one server, and
  `report` finds the knee; `bench/wire_compaction.py` scores cuts, overflows and
  re-reads from the proxy log for every harness. Hold the output cap constant
  so a smaller window is not also a smaller answer budget.
- A/B a construct setting with arms, not by hand: `bench.py task --arm
  auto:'web={search="auto"}' --arm ddg:'web={search="ddg"}' --no-learn
  --tasks …` writes each arm's `[tools]` overlay into its own home,
  interleaves the arms, records each arm's manifest, and `bench.py compare
  result.json --a auto --b ddg` judges them. Edit outcomes (rejections
  by code, recoveries, re-reads) come from the `tool_end` events in the
  project journal (read by `bench/journal.py` as the old `tool` records),
  never from prose.
