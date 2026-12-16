# Code mode in Droid and opencode, against ours (#267)

Read 2026-11-19. Droid is closed source: what follows is from Factory's own
post ([Droid 1.0: Building a Frontier Harness](https://factory.com/news/frontier-harness),
2026-10-29) and [release notes](https://docs.factory.com/docs/changelog/release-notes).
opencode is from source: `anomalyco/opencode` at `6baeebf`
(`packages/codemode/`, `packages/core/src/codemode/`, `packages/core/src/tool.ts`).

## What each one does

| | construct (838e18c) | Droid 1.0 "Script" | opencode 2.x `execute` |
|---|---|---|---|
| Default | off | on, but only for a list of frontier models (GPT-6.x, Claude Fable/Opus 5.x, Kimi K3); other models are chosen per model | on |
| Which tools go inside | all of them (`only`) or none hidden (`optional`) | Script and direct tools are both offered; the model is tuned to choose Script. 2 tool definitions up front, the rest load on demand | MCP, OpenAPI and opencode's own API tools. Core tools (read, edit, write, patch, shell, grep, glob, todo, subagent, webfetch, skill) stay direct (`codemode: false`); they join only under the experimental `full_codemode` flag |
| Engine | QuickJS, fresh per call | JS sandbox, engine not named | its own interpreter (psychoscript): only the features it implements, no real JS engine |
| How the code is passed | JSON string field `code` | "raw input blocks, not escaped strings" for file contents, patches, commands | `freeform: { type: "text" }`: the code is the raw tool input, "no JSON or other wrapper" |
| How tools are declared | TS-style signatures in the tool description, generated from the input schema; no return types | not published | TS signatures in the system instructions, namespaced, with typed outputs; `search()` for a partial catalog; only deltas sent when the catalog changes |
| What a tool returns to the program | `{ok, output (text), data}` | edits return "the same short summary as a direct edit" | a schema-validated machine value (`output`), separate from the text the model would see; `write`/`edit` return a short confirmation |
| What returns to the model | the return value, then `console:` lines | only what the program prints (`text()`), capped; full results are logged where the model can search them; trimming keeps start and end | the value, warnings, then `Logs:`; `maxOutputBytes` with an in-band marker |
| Parallelism guidance | "may run together (Promise.all)" | independent calls run concurrently | "Run independent calls concurrently with `Promise.allSettled`" |
| Long work | 300 s, then stopped | waits up to 5 min then hands back output so far; can run in the background, with a tool to check, wait or stop it | suspend/resume with idempotent and durable tools |
| Permissions inside | each call through the normal prompt | per-call approval at run time, with real values shown for fixed inputs | `before` hooks; a denied call throws |

## What they measured

- Droid, Script vs direct: 15% lower cost on Claude Opus 5.5. Most of the saving
  comes from the 12.5% of scripts with six or more calls. The big wins are
  sweeps: 312 Linear calls in 2 requests instead of an estimated 36, and a
  5,384-job CI sweep with under 0.1% of results reaching the model. No pass-rate
  ablation was published; their Terminal-Bench 4 numbers compare whole harnesses.
- opencode: none published for code mode.
- Ours: on DeepSeek V4.1 Flash, code-only 14/17 against 16/17 off, 6% fewer
  requests; only 16 of 247 programs made 5+ calls.

The construct column above is the prototype at `838e18c`. ADR 0080 now
implements typed returns, a capped answer with the full result kept, and
`Promise.allSettled` guidance.

## What this says about our three questions

1. **Tasks.** Both treat code mode as a tool for wide work. opencode doesn't even
   put the core coding tools in it by default, and Droid's saving is concentrated
   in the rare long scripts. Our tasks are edit-then-test loops, so the modest
   result matches Factory's own breakdown. We need a fan-out task family
   (sweeps, audits, many-file renames, MCP-heavy work) to see the effect.
2. **Model.** Droid turns Script on by default only for frontier models. DeepSeek
   Flash is the kind of model it leaves to a per-model choice.
3. **Implementation.** Typed returns, a capped answer with the full result kept
   and `Promise.allSettled` guidance are now in ADR 0080 (PR #444; parts
   #434/#441). What they do that we still do not: raw-text code input (the
   OpenAI-compatible dialect's tool arguments are JSON, not freeform),
   prompts/descriptions tuned per model, and long programs that run in the
   background instead of being stopped.

## Experiments run (2026-12-16)

- Fan-out and frontier arms: 7 tasks × 1 round on Kimi K3.1 Pro, Opus 5.5 and
  DeepSeek V4.1 Flash; four search tasks (fan-out) and three edit tasks.
  Pooled `bench.py compare`: requests, prompt tokens, completion tokens, wall,
  cost and agent requests `same`; first request tokens `worse`; per-task
  `inconclusive` (n=1). `on` chose codemode in 1/21 runs; `only` forced it
  21/21. Results and table in ADR 0080 Evidence.
- Cheap implementation changes: typed returns, `Promise.allSettled` guidance
  and capped answer are in ADR 0080; raw-text input remains unavailable under
  the OpenAI-compatible dialect; model-tuned prompts were not added.
