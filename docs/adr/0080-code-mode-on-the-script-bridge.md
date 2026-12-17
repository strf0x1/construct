# 0080 — Code mode on the shared script bridge

Status: accepted. 2026-12-16 (proposed 2026-11-28). Implements #267 on
the runtime ADR 0079 set up (#417). Builds on ADR 0056, 0064 and 0079.

## Context

Code mode (#267) gives the model one tool that runs a short JS program over
its other tools: a run of calls costs one model round, and only the
program's answer enters the context. A first prototype (local branch, never
merged, now gone) linked `rquickjs` into core and had its own bridge,
limits and journal shape. It was measured on DeepSeek V4.1 Flash over the
12 issue-236 tasks × 2 (17 cells valid in every run):

| arm | pass | requests | prompt tokens |
|---|---|---|---|
| off | 16/17 | 279 | 3.75M |
| optional | 15/17 | 272 | 3.52M |
| code-only, before API fixes | 14/17 | 306 | 3.82M |
| code-only, after API fixes | 14/17 | 263 | 3.43M |

Three API fixes cut failed programs from 12% to 3.6%: tools callable as
methods (`tools.bash(...)`), `console.log` output kept, and a command that
exits non-zero not aborting the program. `docs/research/codemode-other-harnesses.md`
adds what Droid and opencode do that the prototype did not: `Promise.allSettled`
as the way to batch, a capped answer with the full result kept, raw-text
code input, and typed returns.

Since then ADR 0079 built the runtime all three script roles share:
`construct-script` behind the binary's `script` feature, the confined
`sandbox`, and the tool role's `ctx.tools` (`tool/bridge.rs`), which runs
each call through `Catalog::call_with` under the model's call and journals
it as `Event::ChildTool`. A second bridge for code mode would be a second
copy of the parts that have to be right: what a program may call, cancel,
limits, and the journal.

## Decision

1. **Code mode is a tool script with no file and no state.** `codemode
   { code }` lives in `construct-script` (`tool/code.rs`). Each call compiles
   `code` as the body of `export default async function (ctx, tools,
   console)` into the same confined runtime, and is served by the same
   `tool/host.rs::serve` as a tool script: callable set fixed at the call's
   start (catalog minus scripts, `enable_tools` and the caller), every child
   through `Catalog::call_with` with the session's sandbox and permission
   prompts, journaled as `child_tool` under the model's call, cancel stops
   the program at its next instruction. Core links no QuickJS; `lean` and
   bare builds have no code mode.
2. **One `ctx.tools` contract for every role.** A call (`ctx.tools.call(name,
   args)` or `ctx.tools.<name>(args)`) returns a promise: it resolves to what
   the tool gives a program (decision 9: its value where it declares one,
   else its text), or rejects with a `ToolCallError` (`name`, `code`, `tool`,
   message `"<tool>: ..."`), so `Promise.allSettled` sees a failure. A
   command that ran and exited non-zero resolves too, as `{ output, exit }`.
   This changes tool scripts from #417 too: a call is now awaited, as `run`
   is already async.
3. **Calls run at the same time, as the agent's own do (#267, part 3).**
   A call returns a pending promise at once (`tool/inflight.rs`); the
   program's promise is driven by a loop on its own thread that runs
   QuickJS's job queue and, only when the program has nothing left to do,
   waits off its clock for the next answer and settles that call. No host
   futures in the runtime (rquickjs `futures`, which ADR 0079 left out):
   the async side (`tool/host.rs::serve`) runs the children, read-only
   tools together and a tool that changes things alone, behind a fair lock
   taken in the order the program asked, so a write waits for every call
   asked before it and later calls wait for it; at most `PARALLEL_MAX` (8)
   at once. Child ids are `<call>.<n>` in the order asked, whatever order
   they end in. The answer is returned only after every call the program
   made has ended, awaited or not; a resolver left pending is dropped
   before the runtime is. This replaced "one at a time", where the promise
   was made after the call had run: one failure no longer has to cost the
   others their turn, and a program that starts independent calls together
   pays for the slowest instead of the sum. Tool scripts share it.
4. **Off by default.** `[tools.codemode] mode = "off" | "on"`
   (`CONSTRUCT_TOOLS_CODEMODE` for one run). `on` adds `codemode` to the core
   group beside the other tools (the prototype's `optional`), so the first
   request and the golden snapshots are unchanged unless it is on. Any other
   value fails the catalog build. `only` is decision 8.
5. **What reaches the model.** The program's return value (a string as it is,
   anything else as JSON), then `console:` and its `console.log` lines (at
   most 20 of 500 bytes, the bridge's log limits). Over the session's output
   cap, `Ctx::cap_output` keeps the head and tail and writes the whole answer
   to a file the model can read. A failure says what the program printed,
   and that tool calls made before it did run; none is replayed.
6. **Limits are host constants.** 64 MiB, 10 s of the program's own running
   (time inside tools is not counted, `sandbox::Clock`), 64 tool calls per
   program (tool scripts keep 32).
7. **Children are listed under their parent in the TUI, not over ACP
   (#267, part 4).** A child is announced as it starts with
   `Event::ChildToolStart` (live only, `durable() == false`, streamed with
   `Call::stream` once it has its turn) and settles on its journaled
   `Event::ChildTool`. The TUI lists children as lines under the parent's
   row (`transcript/child.rs`), never as blocks of their own, with the
   argument their tool's `Display` names; collapsed, the latest six under a
   count; a resumed session rebuilds them from the `child_tool` rows alone.
   `codemode`'s own `Display` names `code`. ACP's mapper ignores both
   events, so clients still see only the `codemode` call: showing them
   nested there is a `sprawlcommons-acp` change first.
8. **`only`: code mode in front of the tools (#267, part 2).** With
   `mode = "only"` the model is shown `codemode` in place of every tool a
   program may call (`host::reachable`: not scripts, not `enable_tools`,
   not itself). Core knows nothing of code mode: a tool may say it fronts
   another (`Tool::fronts`), and then `Catalog::model_definitions`, what
   the agent sends, leaves the fronted tools out and asks the front for a
   definition built over theirs (`Tool::front_definition`), and
   `Catalog::call_from_model`, what the agent runs a model's call through,
   refuses a fronted tool with code `fronted` and says to call it from the
   program. `Catalog::definitions` is unchanged, so the learning pass and
   the curator still get their tools whole. Code mode writes the fronted
   tools as `interface Tools { name(args: {...}): Promise<string>; }`
   (`tool/signature.rs`), each with its whole description and each field's,
   so hiding the tools loses nothing the model would have read; a tool that
   declares a return type (decision 9) returns `Promise<T>`. Only the
   groups switched on are written; `enable_tools` stays a direct tool, and
   a group it switches on joins the signatures (and, like any change to the
   tool list, misses the provider's cache once, #187). Since a request now
   names only `codemode`, a resume also restores the groups `enable_tools`
   switched on from its journaled calls. Tools a program cannot reach
   (tool scripts, the `script` tool, a strategy's own tools) stay direct.

9. **Typed returns (#267, part 5).** A tool may declare the JSON schema of
   what a program gets (`Tool::returns`) and set it on `Output::value`, or
   on `ToolError::value` for a failure a program still gets as a value (a
   command that ran and exited non-zero). Code mode and tool scripts get the
   value where declared, else the text; direct calls and journal rows keep
   the text. Under `only`, a signature returns `Promise<T>` for a tool that
   declares one; `on` lists core's typed tools in codemode's description; an
   MCP tool forwards its server's `outputSchema` and gives
   `structuredContent`. Core declares bash `{ output, exit?, job? }`, grep
   `{ matches, total, files }`, glob `{ paths, total }`, write `{ path,
   created, lines }` and edit `{ path, diff }`; read stays text.

## Consequences

- One place to fix or harden a program's reach: a limit, cancel path or
  journal change in `tool/host.rs` or `tool/bridge.rs` applies to tool
  scripts and code mode together. A learned tool (#186) can be a saved
  program in the same shape.
- A program can call any tool in the catalog, routed this turn or not, as a
  tool script can. Routing decides what the model sees, not what it may run:
  each tool's own permission still applies.
- Arms are config overlays: `bench.py task --arm off:'codemode={mode="off"}'
  --arm on:'codemode={mode="on"}'`. The manifest's `tools` list tells them
  apart. A build without `script` (`lean`, bare peers) ignores `mode = "on"`,
  so check `tools` before trusting an arm run on one.
- **Default after measurement.** Off stays off. In the tier-2 run below,
  `on` chose codemode in 1 of 21 runs; `only` forced it in all 21. Every
  off→on and off→only `bench.py compare` pooled verdict is `same` for
  requests, prompt tokens, completion tokens, wall, cost and agent requests,
  and `worse` for first request tokens (deltas +412/+453/+574/+671/+695/+916
  across the six comparisons); every per-task verdict is `inconclusive`
  (n=1). On Opus `only`, 3 of 4 fan-out search tasks saved requests and
  prompt tokens (e.g. search-count 5→3 requests, 21,312→13,406 prompt);
  edit tasks regressed on `only` for DeepSeek (compact-conventions 10→21
  requests, 106,479→220,731 prompt; ext-py-cache-grow 8→70, 153,270→987,036),
  Kimi (ext-py-cache-grow 7→10, 165,563→214,603; ext-ts-base-prefix 11→14)
  and Opus (compact-conventions 8→15, 97,136→182,484). Revisit if
  model-tuned prompts make optional mode chosen and a multi-round fan-out
  suite can judge it.

## Evidence

- Prototype A/B above (#267, comment "implemented and benchmarked").
- `docs/research/codemode-other-harnesses.md` (#295).
- Contract tests: `crates/construct-script/tests/code_mode.rs`; e2e:
  `crates/construct-dev/tests/code_mode.rs` (one program reads a file and
  runs a failing sandboxed command; only its answer reaches the model; two
  `child_tool` rows under its call).
- `only` (decision 8): contract tests in `crates/construct-script/tests/code_mode.rs`
  (shown alone with signatures, a direct `read` refused while a program's
  succeeds) and e2e `only_mode_shows_codemode_alone_and_refuses_a_direct_call`
  (the requests the model got, the refused call's `fronted` code, the
  child row, and the signatures kept across a resume).
- Parallel calls (decision 3): contract tests in
  `crates/construct-script/tests/parallel_calls.rs` (read-only calls
  overlap, a write runs alone in the order asked, the `PARALLEL_MAX` cap,
  the answer waits for an unawaited call, time waiting on calls is off the
  program's limit) and e2e `calls_started_together_all_run_and_settle_on_their_own`.
- Children in the TUI (decision 7): recipe `codemode-children`
  (`docs/feature-map/codemode-children.md`), unit tests in
  `crates/construct-tui/src/transcript/child.rs` (replay, and a child left
  running at a turn's end), and the e2e above asserting one live
  `child_tool_start` per child and none journaled.
- Typed returns (decision 9): unit tests in `tool/signature.rs`, contract
  test `core_tools_give_a_program_values_where_they_declare_them`, and e2e
  `one_program_runs_the_sessions_tools_and_only_its_answer_reaches_the_model`
  (a command's `{ output, exit }`, `grep`'s matches, the types in `on`'s
  description), `only_mode_shows_codemode_alone_and_refuses_a_direct_call`
  (`Promise<string>` for `read`, an object for `grep`) and
  `an_mcp_tools_structured_content_reaches_a_program_as_its_value`.
- Implementation PRs: #434 (decision 1), #437 (decision 8), #441
  (decision 3), #443 (decision 7), #444 (decision 9). The arms are
  `--arm on:'codemode={mode="on"}' --arm only:'codemode={mode="only"}'`.
- Implementation tricks from the research: typed returns (decision 9) landed
  in #444; `Promise.allSettled` guidance is in `tool/code.rs::usage`; the
  capped answer keeps head/tail and writes the whole answer to a file the
  model can read (decision 5). Raw-text code input stays out: the
  OpenAI-compatible dialect's tool arguments are JSON, not freeform input.
  Model-tuned prompts were not added; optional mode was chosen once in 21 runs.
- **Tier-2 A/B, 2026-12-16 (commit b24dff47).** Three arms (`off`, `on`,
  `only`) over 7 tasks × 1 round: four search tasks (`search-callers`,
  `search-count`, `search-hard-unused`, `search-hard-rename`) and three edit
  tasks (`compact-conventions`, `ext-py-cache-grow`, `ext-ts-base-prefix`).
  Result files `bench/results/task-20261216-130336.json` (Kimi K3.1 Pro),
  `task-20261216-131358.json` (DeepSeek V4.1 Flash 1214) and
  `task-20261216-132612.json` (Opus 5.5). Manifests record binary `git_sha`
  `b24dff4713945593a1c8ba3038bce3f3b099edb5`, `git_dirty` false, features
  including `script` and dialect `openrouter` (`dev_dirty` true in the
  `construct-dev` proxy manifest). Medians across the seven tasks:

| model | arm | success | requests | prompt tokens | completion tokens | wall s | cost USD | first request tokens | cache hit |
|---|---|---|---|---|---|---|---|---|---|
| `moonshotai/kimi-k3.1-pro` | off | 100% | 7 | 50,910 | 3,846 | 22.36 | 0.062907 | 2,220 | 65.0% |
| `moonshotai/kimi-k3.1-pro` | on | 100% | 7 | 49,901 | 3,092 | 25.30 | 0.038573 | 2,891 | 69.6% |
| `moonshotai/kimi-k3.1-pro` | only | 100% | 8 | 57,534 | 3,188 | 29.97 | 0.058274 | 2,794 | 69.4% |
| `deepseek/deepseek-v4.1-flash-1214` | off | 100% | 5 | 21,929 | 895 | 8.50 | 0.000836 | 2,613 | 67.4% |
| `deepseek/deepseek-v4.1-flash-1214` | on | 100% | 6 | 32,279 | 1,113 | 9.00 | 0.001231 | 3,308 | 67.0% |
| `deepseek/deepseek-v4.1-flash-1214` | only | 100% | 10 | 56,091 | 1,846 | 17.34 | 0.001071 | 3,025 | 80.9% |
| `anthropic/claude-opus-5.5` | off | 100% | 5 | 22,398 | 1,037 | 13.46 | 0.054055 | 3,686 | 76.3% |
| `anthropic/claude-opus-5.5` | on | 100% | 4 | 25,070 | 1,255 | 18.02 | 0.065292 | 4,602 | 73.6% |
| `anthropic/claude-opus-5.5` | only | 100% | 4 | 23,720 | 1,481 | 16.37 | 0.070007 | 4,139 | 67.0% |

  `bench.py compare` files: Kimi off→on `compare-20261216-131604-1.json`,
  off→only `compare-20261216-131604-3.json`; DeepSeek off→on
  `compare-20261216-131604.json`, off→only `compare-20261216-131604-2.json`;
  Opus off→on `compare-20261216-132645.json`, off→only
  `compare-20261216-132646.json`. All six mark
  `first_request.prompt_tokens` `worse`; `agent_requests`,
  `completion_tokens`, `cost_usd`, `prompt_tokens`, `requests` and `wall_s`
  `same`; every per-task metric `inconclusive` (n=1).
- Journals under `bench/results/journals/task-20261216-130336/`,
  `task-20261216-131358/` and `task-20261216-132612/`: `on` chose codemode
  in 1 of 21 runs (Kimi 1/7: 1 call, 17 child rows, 1 program with ≥5 calls;
  DeepSeek 0/7; Opus 0/7); `only` forced it in all 21 runs (Kimi 51 calls,
  173 child rows, 11 programs with ≥5 calls; DeepSeek 126/210/9; Opus
  34/56/1).
