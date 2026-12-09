# 0083 — Compaction forks the live prefix to reuse the provider cache

Status: accepted, 2026-12-09. Off by default. Amends 0013 (compaction
planner) and 0082 (per-call reasoning effort).

## Context

Compaction is a frequent cost on long runs, and every summary used to be a
fresh, tool-less request: a fixed summarizer system prompt plus a transcript.
None of those bytes are in the provider's prefix cache for the live
conversation, so each summary paid full price for history the model had just
seen. The live main-loop request is the one that keeps that prefix hot.

Sending the summary request as a fork of the live conversation — same model,
same system prompt, same tools, same messages, with a short instruction
appended — lets a prefix-caching provider serve the history at the cache-read
rate. The constraints are provider-specific and were the reason this needed
measurement, not just a flag:

- Only the same model and route can share a prefix. A cheaper summarizer model
  cannot.
- The provider's key includes more than the message text. On OpenRouter,
  `reasoning_effort` is part of it: a fork that sent the summarizer's `none`
  while normal turns omitted it cached 0%. The fork must send the run's own
  effort.
- Anthropic needs an explicit breakpoint. A fork carrying the normal top-level
  `cache_control` writes the whole prefix (the breakpoint sits after the
  appended instruction); the breakpoint has to move to the message immediately
  before the instruction. A tool result can carry one as a text content part.
- An overflow recovery cannot fork: the request it is recovering from did not
  fit.
- A fork must never lose a cut. Every failure falls back to the plain
  summarizer request.

## Decision

- `[compaction] fork` is a boolean, default `false`.
- A cut forks only when `cfg.compaction.fork`, the provider's prefix is warm,
  and the summarizer model is the run's model (`compaction.model` empty or
  equal to `cfg.model`). Warm means the main loop made a request less than 240
  seconds ago and the reason is not `Overflow`.
- The fork request is `messages[..upto]` verbatim, plus a user instruction that
  contains `SUMMARY_SYSTEM` and the word limit. It sends the live tool
  definitions and uses the run's effort, so the provider's key matches the
  normal turn. `temperature` stays `None`; it was measured not to change the
  key on the routes tested.
- On an Anthropic route (`Breakpoint::Request`), `Client::body_fork` removes
  the top-level `cache_control` and marks the message immediately before the
  instruction. A string content becomes `[{type: text, text, cache_control}]`;
  an array gets the mark on its last part. Other routes use their automatic
  prefix cache.
- If the fork does not fit, errors, returns empty text, trips the reasoning
  loop, or hits the output limit, the plain summarizer request runs. The plain
  request sends no tools and keeps `[compaction] reasoning_effort`.
- The `compacted` event carries `summary_fork`: whether the summary that was
  kept came from the fork. `summary_cached` remains the total usage of every
  attempt for that cut, including a fallback, so the forked-only share is
  `summary_cached / summary_prompt` over cuts with `summary_fork = true`.
- Tool calls in a summary answer are not executed. A tool-call answer with no
  text is treated as empty and falls back; the plain request has no tools.

## Consequences

- Same-route summaries reuse the conversation's own bytes. Measured forked-only
  cache shares: 96.5% on Haiku 5.5, 84.8% on a local Qwen4, 59.3% on DeepSeek
  v4.1 through OpenRouter. The DeepSeek number is routing, not prompt
  construction: one cut's summary landed on a backend that had never seen the
  prefix (the probe showed three requests on Relace, Pearl Research and
  Inceptron).
- Cold cache, a different summarizer model, overflow recovery, or a provider
  that does not cache all take the plain path. The feature is off by default
  because the key's contents are provider-specific.
- The key is brittle by design. A tool list that grows mid-session (ADR 0063)
  or a body field that differs from the main turn drops the hit. The fork
  sending the run's effort is what fixed the 0% case; the summary's own
  `reasoning_effort = none` is not sent on a fork.
- `tool_choice: "none"` was tested and not adopted. It enforces no calls and is
  cache-neutral on Anthropic (99.5%, 0 calls), but the local strata engine
  omits the tool definitions from the rendered prompt when tools are disabled:
  the fork prompt shrank by ~168 tokens and cached 0%. A tool-call answer is
  already handled by the empty-text fallback. The empirical base is 0 calls in
  1,974 recorded summary requests.
- Small cuts have a low cached share: the fixed instruction and the new tail
  are a larger fraction of a 4k prompt than of an 8k one. A later change can
  skip forks below roughly 5k prompt tokens, where a miss costs more latency
  than the prefix saves.
- Revisit when there are n≥3 clean runs per route, a `summary_hit` metric
  separate from the fallback usage, and provider pinning for auto-cache routes.
  Provider pinning is the next lever for DeepSeek; the 240-second warm check
  cannot see that a request was routed to another backend.

## Evidence

Probe (`bench/fork_probe.py`, three requests: prime, fork, plain; each run uses
a fresh nonce so the prime is cold):

- Claude Haiku 5.5 on OpenRouter: prime 9,561 prompt / 0 cached, fork 9,611 /
  9,557 cached (99.4%, written 0), plain 8,935 / 0. With
  `tool_choice: "none"`: 99.5%, 0 calls; with `required`: 1 call and 0% (the
  provider adds a tool-use preamble, so that control is not cache-comparable).
- DeepSeek v4.1 on OpenRouter: prime 7,032 / 0, fork 7,064 / 6,912 = 97.8%,
  plain 6,482 / 0, on one backend. A later probe of the same shape landed on
  three different providers and cached 0, which is the routing effect behind
  the agent run's 59.3%.
- Local router (`http://100.84.116.80:8888/v1`, no auth): strata
  `deepseek-v4.1-flash-maya-xs` 99.4% (6.2 s fork vs 9.1 s plain), strata
  `glm-5.3-flash` 99.0% (4.0 vs 6.5 s), tensorfold
  `tf-inkling-2-mini-fitq-dflash2` 99.0% (3.8 vs 6.2 s), strata
  `qwen4-35b-a3b-gsq-rco-iq3s` 99.1% (325 ms vs 1,102 ms).

Agent runs (`compact-recall`, `context_window = 16384`, one round, no learning):

| route | plain | fork | wall | cost |
|---|---|---|---|---|
| Haiku 5.5 | 31 summaries, 0 cached (231840) | 13 summaries, 9 forked, 82.4% aggregate, 96.5% forked-only (233058) | 444 s → 244 s | $0.120 → $0.051 |
| DeepSeek v4.1 | 4 summaries, 0 cached (233510) | 3 summaries, 3 forked, 59.3% (233510) | 133 s → 101 s | $0.021 → $0.014 |
| local Qwen4 | 11 summaries, 0 cached (091824) | 5 summaries, 5 forked, 84.8% (091824) | 129 s → 79 s | not priced |

The Haiku plain and fork arms are separate runs on the same task and window;
the DeepSeek and Qwen4 rows are paired runs. All runs passed the task's six
checks. The Haiku fork's aggregate is below its forked-only share because
`summary_cached` sums the usage of a fork attempt that missed before the plain
fallback was kept.

The negative results are part of the evidence: a top-level breakpoint on the
fork wrote the whole prefix (0% read); moving the breakpoint before the
instruction read 99.5%; moving it further back to an earlier user message
missed (the previous turn's cached boundary is the conversation's end, not an
earlier message); `reasoning_effort: "none"` on the fork cached 0% while the
same request without it read 97.8%; a different `max_tokens` and a different
`temperature` both still hit ~99%.

Tests: `context::compact::tests::a_fork_sends_the_live_prefix_and_tools_then_keeps_its_answer`,
`a_fork_is_skipped_when_the_flag_cache_or_model_does_not_match`,
`a_failed_fork_falls_back_to_the_plain_request`,
`llm::dialect::tests::a_fork_moves_the_breakpoint_before_the_instruction`, and
the end-to-end
`compaction::a_compaction_fork_reuses_the_cached_prefix_and_the_plain_request_does_not`
(mock provider caches tools-then-messages by bytes). Core library: 334 tests.

Reproduce:

```sh
python3 bench/fork_probe.py --model anthropic/claude-haiku-5.5 --prime-top --mark-tool --end-tool
python3 bench/fork_probe.py --model deepseek/deepseek-v4.1-flash-1017
python3 bench/bench.py task --model anthropic/claude-haiku-5.5 --tasks compact-recall \
  --window 16384 --rounds 1 --no-warmup --no-learn \
  --arm plain:'cfg:compaction = { fork = false }' --arm fork:'cfg:compaction = { fork = true }'
python3 bench/fork_report.py --latest
```
