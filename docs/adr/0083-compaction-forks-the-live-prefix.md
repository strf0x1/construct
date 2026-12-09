# 0083 — Compaction forks the live prefix to reuse the provider cache

Status: rejected, 2026-12-09. The long-session test failed (see Consequences);
the default is off and the fork path should be removed. Research only.
Amends 0013 (compaction planner) and 0082 (per-call reasoning effort).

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

- `[compaction] fork` is automatic and default `true`; `false` is a debug
  kill switch, not a tuning knob. A cut forks when the provider's prefix is
  warm, the summarizer model is the run's model (`compaction.model` empty or
  equal to `cfg.model`), and the fork is not in a miss backoff. Warm means the
  main loop made a request less than 240 seconds ago and the reason is not
  `Overflow`.
- A fork is tried until two consecutive kept forks miss the cache. Then forks
  are skipped until the context has grown by `budget/4` (at least 2,048 tokens)
  from the post-cut size; a hit resets the backoff. The first tries are the
  probe: the harness learns the route's behavior instead of asking the user.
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
- The fork instruction names the earlier `<system-reminder>` summary
  explicitly and requires carrying every fact, value, path and answer from it.
  The n=3 post-mortem showed a summary at cut 4 dropping the telemetry answer
  (`97.31 °C`, `S-5ad8f0`); later summaries inherited the loss. The plain
  request labels the earlier summary; the fork now does too, in appended
  instruction bytes that do not touch the cached prefix.
- The `compacted` event carries `summary_fork` (the kept summary came from a
  fork) and `summary_hit` (that kept attempt read cached tokens).
  `summary_cached` remains the total usage of every attempt for that cut,
  including a fallback, so the clean forked share is
  `summary_cached / summary_prompt` over rows with `summary_fork` and
  `summary_hit`.
- Tool calls in a summary answer are not executed. A tool-call answer with no
  text is treated as empty and falls back; the plain request has no tools.

## Consequences

- Same-route summaries reuse the conversation's own bytes. Haiku 5.5 kept 9
  forked summaries, all hits, 96.5% of their prompt cached; local Qwen4 kept 5,
  of which 4 hit at 97.2% and one missed (84.8% aggregate); DeepSeek v4.1 kept
  3, of which two hit and one missed (59.3% aggregate). The DeepSeek miss is
  routing, not prompt construction: one cut's summary landed on a backend that
  had never seen the prefix (the probe showed three requests on Relace, Pearl
  Research and Inceptron).
- At n=3 per route, the cache itself held: fork-hit shares were 96.9% on
  Qwen4, 96.6% on Haiku and 92.6% on pinned DeepSeek, with 0 fork-misses on
  the pinned route. End-to-end is mixed: Qwen4's median wall was 118 s plain
  vs 126 s fork; Haiku 202 s vs 175 s and $0.150 vs $0.127, but the fork arm
  lost one run's answer checks (2/3 full success vs 3/3 plain); pinned
  DeepSeek 78 s vs 128 s and summary cost $0.0079 vs $0.0141. The fork sends
  the full prefix plus tools, while the plain summary sends a capped,
  tool-less transcript, so a high cache share does not guarantee a lower
  total. Fork coverage was partial: 8 of 23 Qwen4 cuts, 29 of 34 Haiku, 16 of
  17 DeepSeek; the rest took the plain path.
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
- OpenRouter routes need pinning: `[provider.extra_body.provider]` with
  `only = ["relace"]` and `allow_fallbacks = false` (or another backend) keeps
  the main loop and the summary on one instance. A fork-only DeepSeek run with
  Relace pinned kept 5 fork-hits at 90.9% and 0 misses (task 6/6), against
  59.3% and one miss unpinned. This is the lever for auto-cache routes; the
  fork cannot see that a request was routed elsewhere.
- The ratio gate was removed after n=5: it skipped 59/66 Haiku cuts (where the
  cache is reliable) and kept most Qwen4/DeepSeek forks, where 10/21 Qwen4
  forks missed. A static size ratio cannot see provider behavior. The
  two-miss backoff is the replacement: Qwen4 stops after two misses; Haiku
  and pinned DeepSeek keep hitting; unpinned DeepSeek stops. Forking is
  automatic, with no user-facing tuning; `fork = false` is only a debug switch.
- If the long-session comparison (many cuts, 8k window) does not beat plain,
  remove the fork path and keep the probe/report as bench tools.
- The long-session comparison failed. DeepSeek v4.1 at an 8k window: plain
  passed 6/6 in 170 s and $0.028 with 25 summaries; the automatic fork hit the
  161-request cap in 432 s and $0.069 with 58 summaries and failed the answer
  checks. Fork hits were 75.3% with 0 misses, so the backoff never engaged; the
  fork summaries were larger and the session compacted more than twice as
  often. Qwen4 and Haiku hit the cap in both arms at 8k, so DeepSeek is the
  comparable route. The default is off; remove the fork path and keep
  `fork_probe.py`/`fork_report.py` as research.
- At n=5 with `fork_max_prompt_ratio = 1.5` (the gate has since been removed)
  the gate behaved as a size proxy,
  not an economics gate: it skipped 59 of 66 Haiku cuts but only 28 of 49
  Qwen4 and 22 of 39 DeepSeek. Cache hits stayed high (96.7% Qwen4, 95.7%
  Haiku, 89.8% DeepSeek), but Qwen4 had 10 fork-misses in 21 forks. End-to-end:
  Qwen4 144 s plain vs 157 s fork, all 10 runs pass; Haiku 240 s / $0.353 vs
  154 s / $0.251, but 5/5 plain vs 4/5 fork; DeepSeek 77 s / $0.081 vs 124 s /
  $0.106, 4/5 plain vs 5/5 fork. The answer-check failure is not fork-specific:
  Haiku's fork failed round 3 and DeepSeek's plain arm also failed round 3.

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
| local Qwen4 | 11 summaries, 0 cached (091824) | 5 forked: 4 hit (97.2%), 1 miss; 84.8% aggregate (091824) | 129 s → 79 s | not priced |

The Haiku plain and fork arms are separate runs on the same task and window;
the DeepSeek and Qwen4 rows are paired runs. All runs passed the task's six
checks. The Haiku fork's aggregate is below its forked-only share because
`summary_cached` sums the usage of a fork attempt that missed before the plain
fallback was kept.

A fork-only DeepSeek run with the backend pinned
(`--provider-extra 'extra_body = { provider = { only = ["relace"],
allow_fallbacks = false } }'`, `task-20261209-095039.json`) kept 5 fork-hits
at 90.9%, 0 fork-misses and 2 plain skips, and passed 6/6 in 178 s. The probe
with the same pin put all three requests on Relace and read 94.4% (6,656 /
7,048) of the fork prompt. The pin is a provider setting, not a fork rule:
`[provider.extra_body.provider]` in the construct config.

The negative results are part of the evidence: a top-level breakpoint on the
fork wrote the whole prefix (0% read); moving the breakpoint before the
instruction read 99.5%; moving it further back to an earlier user message
missed (the previous turn's cached boundary is the conversation's end, not an
earlier message); `reasoning_effort: "none"` on the fork cached 0% while the
same request without it read 97.8%; a different `max_tokens` and a different
`temperature` both still hit ~99%.

n=3 per route (`task-20261209-100430` Qwen4, `102353` Haiku, `103527` DeepSeek
pinned to Relace): fork-hit shares 96.9% / 96.6% / 92.6%, with 0 fork-misses on
the pinned DeepSeek. End-to-end medians: Qwen4 118 s plain vs 126 s fork;
Haiku 202 s vs 175 s and $0.150 vs $0.127, but 3/3 plain vs 2/3 fork full
success (the fork's round 2 failed `answer_exact`, `answer_sensor` and
`answer_reading` while the tests passed); DeepSeek pinned 78 s vs 128 s and
summary cost $0.0079 vs $0.0141. Fork coverage was 8/23 Qwen4 cuts, 29/34
Haiku, 16/17 DeepSeek. The full prefix plus tools can be larger than the plain
capped transcript; a high cache share is not a lower total.

Post-mortem of the Haiku round-2 failure (`102353`, fork `work-3b25a61d`,
session `20261209-171731-0398`): the summaries at cuts 1–3 carried `97.31 °C,
S-5ad8f0, dump-05.log`; the summary at seq 95 (`upto = 14`) dropped the
earlier answer, and every later summary inherited the loss. The final message
says it cannot find the peak. The plain arm retained it. The fork instruction
now names the first `<system-reminder>` message as the earlier summary and
requires carrying its facts; the prefix is untouched.

n=5 with the ratio gate at 1.5 (`task-20261209-110640` Qwen4, `114600` Haiku,
`120721` DeepSeek pinned): fork-hit shares 96.7% / 95.7% / 89.8%; coverage
21/49 Qwen4, 7/66 Haiku, 17/39 DeepSeek. Qwen4 had 10 fork-misses in 21 forks
and 144 s plain vs 157 s fork, all 10 runs passing. Haiku 240 s / $0.353 plain
vs 154 s / $0.251 fork, but 5/5 vs 4/5 full success. DeepSeek 77 s / $0.081
plain vs 124 s / $0.106 fork, 4/5 vs 5/5. The answer-check failure is not
fork-specific: Haiku's fork failed round 3 and DeepSeek's plain failed round 3.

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
