# Proposal 8 — Compaction and KV-cache optimization

Status: Step 1 completed by ADR 0104 on 2026-12-25; Step 2 planned in a
separate worktree (`feat/compaction-cache-fork-v2`); Steps 3–5 captured here
for follow-up sessions. Written 2026-12-13 against `18eb8e7`.

Builds on ADR 0005 (tool groups only grow), ADR 0012 (provider dialects and
prompt caching), ADR 0013 (compaction planner), ADR 0063 (tool growth misses
the cache), ADR 0081 (no per-turn router) and ADR 0082 (per-call reasoning
effort).

## Wire prefix model

Every caching provider (Anthropic, OpenAI, DeepSeek, Gemini and local
llama.cpp / vLLM / strata / MLX) caches a strict left-to-right token prefix:

```text
[ tools[] ] -> [ system message ] -> [ Round 1 ] -> [ Round 2 ] -> ... -> [ Round N ] -> [ tail append ]
```

Any byte change at position `P` invalidates the KV cache from `P` to the end
of the prompt. On Anthropic/OpenRouter, re-prefilled tokens also pay cache
write (`1.25x`) instead of cache read (`0.1x`); on local models they stall
prefill latency.

## Step 1 — Complete tool surface on from request 1 (completed by ADR 0104)

ADR 0063 measured that enabling a tool group mid-session wipes 100% of the KV
cache on the next request (12/12 calls got 0 cached tokens; pre-enabling cut
cost 28% and raised cache hit rate from 58.3% to 77.6%). ADR 0081 / #438
showed capable models keep full task accuracy even with 690 distractor tools.

The everyday built-in optional groups (`web`, `memory`, `history`, `jobs`)
total only 6 tools (~750 tokens), and `skills` is already enabled whenever a
skill library exists. Notably, `jobs` (`job`, ~110 tokens) previously waited
for the first `bash(background = true)` call (`offer_job_tool()`), silently
wiping the entire KV cache mid-turn.

**Change:** Default `[tools] initial` to `["all"]`. Every available group and
configured MCP server is materialized before request one, and the serialized
tool definitions are frozen for the session. `enable_tools` remains an
idempotent compatibility tool in that mode. Small-model configs and bench
arms can explicitly set a custom initial list, including `[]`, to retain lazy
growth for experiments.

## Step 2 — Warm (cache-fork) summarization v2

### Autopsy of the earlier experiment (`feat/compaction-cache-fork`, `5384dc1`)

The earlier branch got 95–99% cache hits on Haiku, local Qwen4, GLM, Inkling
and pinned DeepSeek, but failed two benchmarks (`task-20261209-110640.json`
and `task-20261209-132520.json`) for four specific, fixable reasons:

1. **Slicing backwards into an uncheckpointed middle caused 11/11 Qwen4 misses.**
   `context/compact.rs` built the fork from `self.messages[..upto]` instead of
   the full live `self.messages[..]`. Hybrid SSM/linear-attention models
   (`qwen4-35b-a3b` Gated DeltaNet) and explicit-breakpoint providers
   (Anthropic) only hold cache checkpoints at exact prior request boundaries.
   In `task-20261209-110640.json`, 14/14 hits matched an earlier `MAIN`
   request's exact message count (`cached == prev_prompt - 4`), and 11/11
   misses sliced to a message count that had never been the end of a prior
   `MAIN` request (after an elide cut or inside a resumed kept tail).
2. **Oversized fork summaries left post-cut prompts above `threshold` (DeepSeek 8k).**
   At 8k (`budget = 7168`, `hard = 5017`, `target = 3584`), `plan()` assumed
   `summary_allowance = 716` tokens, while `max_tokens` allowed `budget / 4 =
   1792` tokens and the fork kept `self.effort` (thinking on). Fork summaries
   averaged 1,541 tokens (median 1,594), pushing 9/20 post-cut `MAIN` requests
   above `hard = 5017` on the very next step and causing a 58-summary spiral
   (vs 25 in plain).
3. **Thinking bleed and tool-call leakage on forked summaries.**
   Sending `self.effort` on local routes (copied from Anthropic's OpenRouter
   cache-key quirk) caused local Qwen4 to burn all `3,584` output tokens on
   reasoning (`finish_reason = "length"`). Leaving `tools` unconstrained also
   let Qwen4 answer a fork with `finish_reason = "tool_calls"`.
4. **Kept-tail redundancy.**
   When the fork reads the full live history through the latest round, keeping
   `keep_rounds = 4` verbatim after the summary duplicates content and shrinks
   runway on small windows.

### Planned v2 fixes (bench before shipping)

- **Fork on the full live prefix** (`self.messages[..]`), never slicing
  backwards to `upto`, so `self.messages[..prev_main_len]` matches the last
  `MAIN` checkpoint 100% of the time (including hybrid SSM/DeltaNet models and
  Anthropic).
- **Enforce `target` after the summary returns:** if `summary + kept_tail`
  exceeds `target`, shrink `keep_rounds` down (all the way to `0` when the
  fork summarized the full conversation, keeping the pinned user request
  verbatim) so a verbose summary never lands above `hard`.
- **Keep fork outputs short and tool-free:** cap non-thinking fork output near
  `summary_allowance`, explicitly instruct plain-text-only output, and probe
  `tool_choice: "none"` + local `template_thinking: false` (which only appends
  `<think>\n</think>\n` after the cached prefix) with `fork_probe.py`.
- **Bench:** compare plain vs fork v2 on `compact-recall`, `compact-long-fix`,
  and `compact-conventions` at 16k–32k windows on local models and caching API
  routes before deciding whether to enable by default.

## Step 3 — Compaction defaults and smarter elide gate (future session)

- **Sawtooth cache-miss tax:** cutting from `threshold` (`T`) to `target` (`G`)
  re-prefills `G * B` uncached tokens to gain `(T - G) * B` tokens of runway —
  a tax of `G / (T - G)`. Today's `0.7 -> 0.5` is `2.5x`; moving toward
  `0.80–0.85 -> 0.40–0.45` cuts the tax roughly in half and lets many tasks
  finish without compacting at all. Consider an optional absolute token cap so
  1M-window models do not wait until 850k tokens.
- **Raise `keep_results` (`2 -> 4`) and `MIN_ELIDE` (`600 -> ~2000` bytes):**
  ADR 0013 already showed `keep_results = 4` lowered median tokens (369k vs
  605k), requests (28 vs 42), and wall time (416s vs 657s) by avoiding
  stub re-runs on the active working set. Stubbing a 600-byte result in Round
  1 destroys 50k+ tokens of KV cache to save ~100 tokens.
- **Don't pay two back-to-back cache misses:** if `Mode::Elide` won't reclaim
  a meaningful share of `before` (e.g. leaves `after` barely below `target` so
  a `Summarize` will fire two rounds later, or only after eliding destroys
  originals the summarizer would have wanted), skip directly to `Summarize`.
- **Better shell stubs:** keep tail lines alongside the first line in
  `compact::stub`, since build/test failures appear at the end of stdout/stderr.

## Step 4 — Provider cache breakpoints and resume stability (future session)

- **Static `system` cache breakpoint for Anthropic (`llm/dialect.rs`):**
  `Breakpoint::Request` currently sets only top-level `cache_control: ephemeral`
  (one moving breakpoint at the end of the request). Adding a static
  `cache_control: ephemeral` on the `system` message guarantees `tools + system`
  (including `AGENTS.md`, memory, and the skill index) stays cached across
  compaction cuts and turn-boundary thinking drops.
- **Gemini tool-loop caching (`llm/dialect.rs`):**
  `Breakpoint::LastPrompt` only marks the last `system` or `user` message, so
  multi-step tool loops (1 user message + 25 assistant/tool rounds) never cache
  the growing tool history. Probe whether OpenRouter now honors top-level
  `cache_control` or tool-message breakpoints for `google/*` models (and check
  implicit caching rates).
- **Stable `system` prompt on resume (`agent/restore.rs`):**
  `Agent::build` currently rebuilds `system` with live `gitstate`, `date`,
  `memory`, and `skills` and overwrites message 0 via `context.set_system`. Any
  git status change or memory edit before `construct run -c` invalidates 100%
  of the KV cache on resume. Keep the recorded `system` message verbatim on
  resume and append any changed `gitstate`/memory delta as a tail
  `<system-reminder>` instead.
- **Session-stable `prompt_cache_key` (`llm/dialect.rs`):**
  When `[provider] prompt_cache_key = true`, derive the key from the durable
  `session_id` rather than `construct-{pid}-{seq}` so resumed sessions keep
  cache-affinity routing on OpenAI / vLLM / SGLang.

## Step 5 — Image eviction and message-level prefix observability (future session)

- **Move image eviction out of the rolling wire window (`llm/image.rs`):**
  `wire_messages()` currently injects a synthetic `user` message for tool
  images and deletes it once the tool call is `> KEEP_ROUNDS` (3) rounds old,
  silently breaking the KV cache 3 rounds after any screenshot read. Keep
  images stable on the wire until a compaction cut drops or elides them.
- **Message-level prefix break tracking (`agent/prefix.rs`):**
  `prefix::Tracker` currently hashes only `model`, `system`, `defs`, and a
  `compacted` flag. Hashing the serialized wire message sequence (or recording
  the first diverging message index and invalidated byte/token count) makes
  every silent mutation visible in `cache/prefix_break` notes.
