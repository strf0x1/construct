# 0080 — Code mode on the shared script bridge

Status: proposed. 2026-11-28. Implements the first part of #267 on the
runtime ADR 0079 set up (#417). Builds on ADR 0056, 0064 and 0079.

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
   args)` or `ctx.tools.<name>(args)`) returns a promise: it resolves to the
   tool's text, or rejects with a `ToolCallError` (`name`, `code`, `tool`,
   message `"<tool>: ..."`), so `Promise.allSettled` sees a failure. A
   command that ran and exited non-zero resolves with its output, ending
   `[exit N]`. This changes tool scripts from #417 too: a call is now
   awaited, as `run` is already async.
3. **Calls run one at a time.** The promise is made after the call has run.
   Concurrency would need host futures in the runtime (rquickjs `futures`),
   which ADR 0079 left out; revisit when a fan-out task shows the cost.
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
7. **Children stay out of the UI and ACP.** They are journaled, never
   streamed (`Call::child`); clients see only the `codemode` call. Showing
   them nested is a `sprawlcommons-acp` change first.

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
   so hiding the tools loses nothing the model would have read. Only the
   groups switched on are written; `enable_tools` stays a direct tool, and
   a group it switches on joins the signatures (and, like any change to the
   tool list, misses the provider's cache once, #187). Since a request now
   names only `codemode`, a resume also restores the groups `enable_tools`
   switched on from its journaled calls. Tools a program cannot reach
   (tool scripts, the `script` tool, a strategy's own tools) stay direct.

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
- Revisit the default after a fan-out task family and a frontier-model run
  (#267's open questions); revisit serial calls if programs with many
  independent slow calls show up there.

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
- No tier-2 run of this implementation yet: the arms are
  `--arm on:'codemode={mode="on"}' --arm only:'codemode={mode="only"}'`.
