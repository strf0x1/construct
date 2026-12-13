# 0089 — Compaction forks the full live prefix to reuse provider KV caches

Status: accepted, 2026-12-13. Amends 0013 (compaction planner) and 0082
(per-call reasoning effort).

## Context

Under ADR 0013, every compaction summary builds a fresh, tool-less request: a
fixed summarizer system prompt plus a flattened transcript with tool results
capped to 2,000 characters. None of those bytes match the live conversation's
KV-cache prefix, so every summary pays full uncached prefill — especially
costly on local models (where prefill is compute-bound) and on caching API
routes.

An earlier experiment (`feat/compaction-cache-fork`, `5384dc1`) forked
summaries onto the live prefix, hit 95–99% cache on probes, and was rejected
after two regressions: 11/25 cache misses on local Qwen4 (a hybrid DeltaNet/SSM
model) and a 58-summary spiral on DeepSeek at an 8k window. Forensic analysis
of those traces exposed four implementation bugs:

1. **Slicing backwards into uncheckpointed history.** The earlier branch built
   the fork from `self.messages[..upto]`. Hybrid SSM/DeltaNet servers and
   explicit-breakpoint providers only hold checkpoints at exact prior request
   boundaries. All 14 Qwen4 hits matched a prior `MAIN` message count; all 11
   misses sliced to a message count that had never ended a prior `MAIN` request
   (after an elide cut or inside a resumed kept tail).
2. **Oversized fork summaries left the next turn above `threshold`.** `plan()`
   chose `upto` assuming `summary_allowance` tokens, while `max_tokens` allowed
   `budget / 4` (2.5× larger at 8k) with thinking enabled. When DeepSeek
   returned 1,594-token fork summaries, 9/20 post-cut prompts landed above
   `hard = 5,017` on the very next step and immediately re-compacted.
3. **Double-subtracted output reserve in the window check.** Checking
   `size + max_tokens <= budget` subtracted the turn's output reserve twice,
   rejecting valid forks on tight windows.
4. **Tool-call leakage.** Leaving tools present without an explicit no-tool
   instruction let Qwen4 answer a fork with `finish_reason = "tool_calls"`.

Probing local oMLX (`Qwen4-35B-A3B-oQ3h-mtp`) also established two hard cache
constraints: both `chat_template_kwargs.enable_thinking = false` and
`tool_choice = "none"` drop oMLX cache reuse from 99.2% to 0.0% (the former
alters the rendered template/cache key; the latter strips tool definitions from
the prompt). A fork therefore must keep the live turn's own `effort` and
untouched `tools` array.

## Decision

1. **`[compaction] fork` defaults to `true`, with `fork = false` as opt-out.**
   A compaction summary forks when `cfg.compaction.fork` is true, the
   summarizer model is the session's own model (`compaction.model` empty or
   equal to `cfg.model`), the provider cache is warm (a live turn request was
   sent less than 240 s ago), and `reason != Reason::Overflow`.
2. **Fork on the full live prefix (`self.messages[..]`), never sliced to
   `upto`.** Appending one user instruction (`compact::fork_instruction`) onto
   the full live `self.messages` (with the live `tools`, `self.effort`, and
   presented/inlined images when vision is active) guarantees an exact prefix
   match to the immediately preceding `MAIN` request's checkpoint on hybrid
   SSM/DeltaNet servers, standard prefix caches, and Anthropic alike. The
   instruction explicitly forbids tool calls and requires carrying forward all
   facts from any earlier `<system-reminder>` summary.
3. **Fit check against the true context window.** The fork runs when
   `size(fork_msgs) + fork_cap <= window * 95 / 100`. When the session itself
   runs with `provider.reasoning_effort = "none"`, `fork_cap` is tightened to
   `summary_allowance(budget).max(512)`; otherwise it uses
   `summary_max_tokens(budget)`.
4. **Post-summary tail trimming (`compact::fit_fork_cut`).** Because the forked
   summary read the entire live conversation `1..msgs.len()`, if
   `summary + kept_tail` exceeds `target`, `fit_fork_cut` progressively trims
   redundant kept rounds (up to `msgs.len()`, keeping the verbatim pinned
   request) until the post-cut size fits under `target`.
5. **Anthropic breakpoint placement (`llm/fork.rs`).** On `Breakpoint::Request`
   routes (`anthropic/*` on OpenRouter), `Client::body_fork` removes the
   top-level `cache_control` and places `cache_control: ephemeral` on the
   message immediately before the appended instruction so the fork reads the
   cached prefix.
6. **Fallback and observability.** Any fork error, empty/tool-only reply,
   reasoning loop, or `length` refusal falls back cleanly to the plain
   tool-less summarizer (and from there to the mechanical digest). Additive
   fields `summary_fork` and `summary_hit` on `Event::Compacted` record whether
   the kept summary came from a fork and whether that kept attempt read cached
   tokens.

## Consequences

- Same-model warm summaries reuse the live KV cache across local MLX/hybrid-SSM
  models and cloud caching providers (27/27 kept fork hits, 0 misses across all
  measured routes) and see full, untruncated tool outputs rather than a
  2,000-char-capped transcript.
- Users or bench arms that want the old cold tool-less summarizer can set
  `[compaction] fork = false`, or configure a separate cheaper `[compaction]
  model` (which automatically skips forking).
- Follow-up opportunities observed in the traces (left out of this ADR to keep
  the shipped code identical to the measured binary):
  - **Higher fork coverage on tight windows:** clamping `fork_cap` down to
    available window headroom (when `>= summary_allowance`) instead of skipping
    to `plain` when `size + budget/4 > window * 0.95`.
  - **Zero Anthropic cache writes on summaries:** placing the Anthropic fork
    breakpoint at `prev_main_len - 1` (before the newly-appended round about to
    be compacted away) and omitting `cache_control` on one-shot cold `plain`
    summaries.
- Revisit if a widely used provider bills cache reads on full-prefix forks
  higher than cold truncated transcripts or shows systematic recall regressions
  relative to `plain`.

## Evidence

### Online cache probes (`bench/fork_probe.py`, `--end-tool --tokens 4000`)

| Route | Variant | Prompt | Cached | Share | Fork wall vs plain |
|---|---|---:|---:|---:|---|
| oMLX `Qwen4-35B-A3B-oQ3h-mtp` | baseline (matched prefix) | 5,431 | 5,390 | **99.2%** | **1,317 ms** vs 7,131 ms (**5.4×**) |
| oMLX `Qwen4-35B-A3B-oQ3h-mtp` | `--fork-no-think` (`enable_thinking=false`) | 5,434 | 0 | 0.0% | 7,992 ms vs 7,248 ms (cache bust) |
| oMLX `Qwen4-35B-A3B-oQ3h-mtp` | `--fork-tool-choice none` | 5,219 | 0 | 0.0% | 7,676 ms vs 7,244 ms (strips tools) |
| OpenRouter `anthropic/claude-haiku-5.5` | `--prime-top --mark-tool` | 8,778 | 8,722 | **99.4%** | 906 ms vs 949 ms (0 cache writes) |
| OpenRouter `deepseek/deepseek-v4.1-flash-1017` | `--provider-only modelrun` | 5,549 | 5,504 | **99.2%** | 1,005 ms vs 1,162 ms |

### Tier 2 A/B benchmarks (`compact-recall`, `--no-learn --no-warmup`, `plain` vs `fork`)

Local result files (gitignored under `bench/results/`): `task-20261213-145810.json`
(oMLX Qwen4 16k), `task-20261213-152600.json` (Haiku 5.5 16k),
`task-20261213-154238.json` (DeepSeek v4.1 16k pinned `modelrun`),
`task-20261213-160500.json` (DeepSeek v4.1 8k regression stress test).

| Model & Window | n | Success (`plain` → `fork`) | Wall median | Cost median | Requests median | Prompt tok median | Summaries (`plain` → `fork`) | Kept fork hits / misses |
|---|---:|---|---:|---:|---:|---:|---:|---:|
| oMLX `Qwen4-35B-A3B-oQ3h-mtp` (16k) | 3 | 2/3 → **3/3** | 290s → **203s** (−30%, `better`) | local | 42 → **26** (−38%) | 299k → **180k** (−40%) | 9 → **4** | **3/3 hits, 0 misses** (77.2%, max 95.7%) |
| `anthropic/claude-haiku-5.5` (16k) | 3 | 2/3 → 2/3 | 222s → **194s** (−13%) | `$0.063` → **`$0.051`** (−19%) | 60 → **45** (−25%) | 394k → **304k** (−23%) | 47 → **41** | **11/11 hits, 0 misses** (73.4%, max 92.5%) |
| `deepseek/deepseek-v4.1-flash-1017` `modelrun` (16k) | 3 | 2/3 → **3/3** | 162s → 168s (+4%) | `$0.012` → `$0.013` | 58 → **38** (−34%) | 412k → **278k** (−33%) | 18 → **15** | **6/6 hits, 0 misses** (82.7%, max 92.1%) |
| `deepseek/deepseek-v4.1-flash-1017` `modelrun` (8k) | 1 | 0/1 (over budget) → **1/1 (6/6)** | 698s → **602s** (−14%) | `$0.051` → **`$0.044`** (−14%) | 161 → **129** (−20%) | 576k → **520k** (−10%) | 58 → **45** | **7/7 hits, 0 misses** (78.3%) |

Against the decision:
- `compaction.summary_share` rose (`bench.py compare` verdict `worse` on oMLX
  Qwen4 5.2% → 9.8% and DeepSeek 16k 9.8% → 19.7%) because each forked summary
  carries the full live prefix (mostly cached) while total agent prompt tokens
  shrank by 33–40%, raising the ratio even when total tokens and wall time
  fell.
- At 16k on DeepSeek, median wall time was slightly higher (+6s) and cost flat
  (`$0.0127` vs `$0.0123`) while pass rate rose 2/3 → 3/3 and total prompt
  tokens fell 33%.
- One of 4 oMLX Qwen4 fork attempts (`r2 #28`) hit `length` (3,584 tokens) and
  fell back cleanly to `plain`.

Tests: `compact::summary::limit_tests::fit_fork_cut_trims_redundant_kept_rounds_when_summary_is_verbose`,
`context::compact::tests::full_prefix_fork_sends_all_live_messages_and_trims_verbose_tail`,
`llm::fork::tests::moves_top_level_breakpoint_onto_pre_instruction_message`, and
e2e `compaction::a_compaction_fork_reuses_the_full_live_prefix_and_plain_does_not`.
