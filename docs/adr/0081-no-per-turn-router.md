# 0081 — No per-turn router: the model picks from an index

Status: accepted, 2026-11-30. Supersedes the routing half of 0003 (the
learning gate's wording and option order still stand). The tool-surface
half is amended by 0104: the default surface is complete and frozen, while
custom initial lists retain lazy growth.

## Context

Every user turn, `crates/construct-core/src/router/` decides which optional
tool groups, MCP servers and skills to put in front of the model, so the first
request stays small (AGENTS.md: "core tools only; everything else is routed
per turn"). With `TYPESAFE_API_KEY` set, Jev answers one strict yes/no
question per group and server plus a choice over the skill library
(ADR 0003). Without the key, or when Jev fails, a local lexical router
answers. The model can still switch a group on itself with `enable_tools`,
whose description already lists every group and MCP server it can switch on,
one line each (ADR 0005).

Two pilots measured whether this is worth it (`docs/research/tool-menu-and-retrieval.md`):

- **#438, menu size.** With routing off and 690 real MCP distractors in every
  request, capable models finished every task they finished without them.
  The cost was prompt tokens, wall time and some wrong-neighbour calls the
  models recovered from, not outcomes.
- **#439, retrieval.** On the same queries, a chat model reading a one-line
  index of the whole catalog beat the Jev router on coverage, precision and
  false suggestions. The Jev router suggests something on about a third of
  turns that need nothing. It has no notion of scripts. The local router
  finds almost nothing that isn't named outright.

A router false positive is not free. Groups only grow (ADR 0005), so every
wrong suggestion stays in the tool list for the rest of the session.

The options were:
1. keep the Jev router and fix its over-suggestion;
2. replace it with a cheaper shortlist (BM25, embeddings) plus a judge;
3. drop per-turn routing and let the session's own model choose from an
   index.

Option 3 is the only one the evidence favours. It is also the only one that
removes code and a network dependency instead of adding them. The cost is the
small-model case: #438's 1.7B model broke on a large menu. construct is not
meant to run models that small. A small model fine-tuned on construct
sessions is expected to learn the index like any other part of the prompt.

## Decision

construct does not route per turn. Concretely:

1. `crates/construct-core/src/router/` (Jev and local) is deleted, along with
   `RouterConfig` and the `[router]` table, `CONSTRUCT_ROUTER`, `router::warm`
   and the agent's HTTP client for it, the `construct route` command
   (`crates/construct/src/cli/evals.rs`), and the agent's call to it in
   `agent/user_turn.rs`. An old `config.toml` with a `[router]` table still
   loads: `Config` does not deny unknown fields, and the table is ignored.
   The splash no longer shows a `router` row.
2. Groups and MCP servers are switched on by `[tools] initial`, by the
   model through `enable_tools`, by a user's `/skill`, or by the session's
   own rules. ADR 0104 makes the default `all` initial list materialize every
   available group and freeze the serialized definitions before request one;
   an explicit custom initial list retains the former only-grow behavior.
   MCP servers in a fixed session start through the normal policy path before
   request one; custom initial lists can still start them on first enable.
3. Global skills get an index the model reads: one `- name: description` line
   per live skill, in the system prompt beside the project kit list that is
   already there. It is built once at session start and not rebuilt mid-session,
   so the prompt prefix stays cached. A skill created mid-session is reachable
   through `skill_manage list` and is indexed from the next session. When the
   library is non-empty, the skills group is on from the first request, so the
   index never names a tool the model cannot call. `prompt::skill_reminder` and
   the per-turn suggestion it carried go away.
4. `router::overlap`, the word-overlap score the learning pass uses (`learn/gate.rs`,
   `ledger.rs`, `playbook.rs`), moves into `learn/`. It was never routing.
5. `Event::Route` stays in `event.rs` (the event vocabulary is additive-only
   and old journals hold it) but is no longer emitted. Resume still reads
   the groups an old session's routes switched on. The manifest's
   `router_mode` is kept for old journals and no longer written; a defaulted
   `jev_mode` takes its place. The skill usage file's `suggested` counter is
   kept and no longer counted, and the curator no longer reads it.
6. Jev remains for the learning pass only (gate, recurrence, repeat checks:
   `learn/`, `jev.rs`). Its settings move from `[router]` to a `[jev]` table
   (`mode = "auto" | "off"`, `model`, `url`; `CONSTRUCT_JEV` for one run).
   `mode = "off"` replaces `router.mode = "local"` as the way to keep learning
   off Jev with a key set. `TYPESAFE_API_KEY` stays optional and now affects
   only learning.
7. The bench drops what measured the router itself: the routing half of
   `bench/jev/eval.py` (the gate half stays), and the capability bench's `local`
   and `jev` arms, which shell out to `construct route`. Their result files
   stay as history. `bench.py routing` becomes `bench.py discovery`: the same
   release-signing task, a 16-skill library and a request that doesn't use
   the right skill's words, now scoring whether the model loads the right
   skill from the index (`right_skill_loaded`) instead of what a router
   suggested.

AGENTS.md changes with it. The no-router rule remains: nothing decides a
turn. The first-request rule is now the complete default `all` surface,
frozen before request one, with explicit custom initial lists available for
lazy experiments (ADR 0104). The "Router/gate changes" rule becomes a
gate-only rule.

## Consequences

- One network call and its 100–160 ms leave every user turn, along with
  their failure modes (breaker, timeout, the local fallback). Two modules, a
  config table and a CLI command go.
- The first request grows by the skill index plus the skill tool's schema
  when a library exists. That cost is paid once and cached. It grows with the
  library, while the router's cost was per turn.
- Turns that need nothing get nothing they didn't ask for. The router's 32%
  false-suggestion rate, each one permanent under ADR 0005, is gone.
- What the model can't see in the index or in `enable_tools` it won't find.
  Descriptions carry the whole weight, and they must say when to use a
  capability, not only what it is. #438 found this mattered more than menu
  size.
- Small, unadapted models lose the only filter they had. This is accepted.
- The golden request snapshots change: the first request gains the index and
  the skill tool, and the "routed skill/web/MCP" snapshots lose their route.
  They are re-recorded in the implementing PR, which says so.

Revisit if:
- the skill index grows past what a request can carry cheaply (the #439
  catalog index was about 13k tokens for 393 units, and a model handled it
  well);
- a real-model run shows the session model choosing worse from the index than
  the dedicated routing call measured below;
- construct is pointed at small models as a supported target.

## Evidence

Bench code and data: `bench/menu_size.py`, `bench/menu/`, `bench/capability/`.
Write-up: `docs/research/tool-menu-and-retrieval.md`. Issues: #438, #439.

**#438 menu size** (2 rounds, 12 runs per arm, routing off, every tool on the
wire from the first request; Inkling result `bench/results/task-20261129-064628.json`):

| Model | m0-clear | m690-clear | m0-vague | m690-vague |
|---|---|---|---|---|
| Inkling 2 Mini (local) | 12/12 | 12/12 | 12/12 | 12/12 |
| ERNIE 5.5 flash | 12/12 | 12/12 | 12/12 | 12/12 |
| Nemotron 3 ultra | 12/12 | 12/12 | 10/12 | 10/12 |
| LFM 3 1.7B | core-fix passed at 0 distractors, failed at 690 (9–15 distractor calls, no core-tool call); 7 valid runs (free daily cap) | | | |

690 distractors cost about 11–12× the prompt tokens (cache hits near 90%),
about 2× the wall time, and more wrong-neighbour calls. For ERNIE these went
0.08, 0.25, 0.50 and 0.92 per run across the four arms.

**#439 retrieval**, test split (137 queries from families tuning never saw),
360-entry catalog. Jev and BM25+Jev from `bench/results/capability-20261129-062324.json`;
BM25 and ERNIE (`baidu/ernie-5.5-flash-preview:free` on OpenRouter) from
`bench/results/capability-20261130-043923.json`:

| Arm | Decision | Coverage | Precision | False suggestion, core-only turns | p50 |
|---|---|---|---|---|---|
| BM25 (tuned) | 0.56 | 0.53 | 0.62 | 0.42 | 0.2 ms |
| Jev router | 0.63 | 0.81 | 0.59 | 0.32 | 100–160 ms |
| BM25 top-k judged by Jev | 0.67 | 0.43 | 0.92 | 0.00 | ~120 ms |
| ERNIE, whole catalog index | **0.88** | **0.84** | **0.92** | **0.02** | 4.2 s |
| ERNIE judging BM25's top 8 | 0.79 | 0.64 | 0.89 | 0.02 | 4.3 s |

Local router (pilot, `capability-20261129-062007.json`): coverage 0.31,
precision 0.44, false suggestion 0.30.

Full catalog (1,029 entries, 393 units):
- The Jev router scored coverage 0.78, precision 0.49 and false suggestion
  0.32. Its scripts coverage was 0.08.
- ERNIE reading the whole 1,029-entry index (`bench/results/capability-20261130-214935.json`,
  all 137 test queries) scored decision 0.83, coverage 0.81, precision 0.82
  and false suggestion 0.05. Its scripts coverage was 0.75. ERNIE judging
  BM25's top 8 scored coverage 0.58, precision 0.78 and false suggestion
  0.08. At this size, too, the index beat the router on every measure, and
  shortlisting first lost coverage.

Against this decision, or not yet shown:

- The ERNIE arm is a dedicated routing call, told to pick capabilities. It is
  not the session model choosing from an index mid-task. #438 supports the
  inference with one made-up platform and full schemas, but no bench has
  measured the design above end to end. The implementing PR runs tier 2
  (`bench.py task` on the `menu-*` tasks and a skill-routing task, with a
  real model) before merge: `bench.py discovery` and the `menu-*` tasks.
- The Jev router's coverage (0.81) was the best of the cheap arms, and in
  `bench/results/routing-20261020-111915.json` the choice-era Jev router
  suggested the right skill in 6 of 6 runs, with a median of 17 requests
  against 28 for the local router. That run compares Jev with the local
  router, not with an index, and predates the strict-noul wording.
- In that same run, the model loaded a skill via `enable_tools` at call
  14–21 in 4 of 6 local-router runs. That shows the escape hatch works, but
  also that a model without a suggestion can take many calls to find one.
  The skill index in point 3 is meant to close that gap.
- Small samples: 6–23 queries per style in #439, and 2 rounds per arm in
  #438. The generated #439 labels were judged by one local model and not
  hand-checked.
- ERNIE's latency (p50 4.2 s, p95 20–40 s on the free tier) would rule it out
  as a router. It is irrelevant here only because the decision adds no
  routing call.
