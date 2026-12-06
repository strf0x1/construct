# 0082 — Reasoning effort is set per call; summaries think none by default

Status: accepted, 2026-12-05. Amends 0012 (dialects): with the opt-in
`template_thinking`, one non-standard field (`chat_template_kwargs`) can
reach an `openai`-dialect server. Answers #455; evidence in #452.

## Context

Construct sent no reasoning setting, so the server's default decided. With
a local thinking model (tf-inkling on tensorfold, started with `--thinking`)
every request ran in thinking mode, compaction summaries included. In the
#452 runs, 8 of 9 summary attempts on two tasks were refused at the 12,192
token output limit; 3 of them had written 0 characters, the whole limit
spent reasoning (tensorfold: "a reply reached max_tokens while still
thinking"). Each refusal cost 45–60 s and fed the compaction thrash in #453.
The same runs show the other harnesses sending `effort=high` on the main
loop while construct sent nothing, so reasoning effort was also an
uncontrolled variable in cross-harness comparisons.

Servers spell this three ways:

- OpenAI and most OpenAI-compatible servers: the standard `reasoning_effort`
  (`"low"`, `"medium"`, `"high"`; some accept `"none"` or `"minimal"`).
- OpenRouter: a `reasoning` object, `{ "effort": ... }`.
- Local servers that switch thinking in the chat template (vLLM, SGLang,
  llama.cpp, tensorfold): `chat_template_kwargs: { "enable_thinking": false }`.
  Some of them reject `reasoning_effort: "none"` (tensorfold validates some
  model families to `low`/`medium`/`high`/`max`), and tensorfold logs
  `effort=none` for a request that set nothing, so the standard field alone
  may not turn thinking off there.

## Decision

- `Effort` is `default` (send nothing), `none`, `low`, `medium` or `high`.
  `llm::Request` carries one per call; `Effort::Default` takes the
  endpoint's `[provider] reasoning_effort` (also on `[providers.<name>]`),
  itself `default` unless set.
- `Provider::shape` writes it: OpenRouter gets `reasoning: { effort }`;
  otherwise the standard `reasoning_effort`. With `template_thinking = true`
  the request also gets `chat_template_kwargs.enable_thinking` (false for
  `none`, true otherwise), and `none` sends only that switch. The plain
  `openai` dialect still sends only standard fields unless the user opts in.
- `[compaction] reasoning_effort` sets the summarizer's call and defaults to
  `none`. A 400 whose body names an effort field (`reasoning_effort`,
  `chat_template_kwargs`, `enable_thinking`) is an `EffortRejected`; the
  summarizer then asks once more without the field and the run records a
  `provider/param_rejected` note. The main loop has no fallback: its effort
  is opt-in, and a rejection fails the call with the server's message.
- The learning pass and probes send `Effort::Default`, as before.
- `/effort <level>` in the TUI sets the main loop's effort for the session.
  The journal's `model` row carries it (`effort`, absent for `default`), so
  resume asks for the same; `/model` keeps it.

## Consequences

- Summaries on thinking models stop spending their limit on reasoning, on
  every provider that honours the field, without configuration. A provider
  that rejects `none` costs one fast 400 per summary and a note.
- Local users set `template_thinking = true` on their provider to turn
  thinking off where only the chat template can.
- The main loop's effort is now a recorded, comparable setting; bench runs
  that compare harnesses should set it.
- `minimal`, `xhigh`, `max` and numeric budgets are not offered; add a
  variant when a provider needs one. If a summary needs reasoning to be good
  enough (measured, not assumed), raise `[compaction] reasoning_effort`.

## Evidence

#452 (cross-harness runs, 2026-12-04: `compacted` events, tensorfold log
lines), #453 (thrash), #454 (refused summaries' reasoning tail). Tests:
`compaction::summaries_ask_for_no_reasoning_and_the_main_loop_for_the_providers_effort`,
`compaction::a_template_switch_turns_summary_thinking_off_and_leaves_the_main_loop_alone`,
`compaction::a_provider_that_rejects_the_effort_gets_the_summary_again_without_it`,
and the `llm::dialect` unit tests.

Measured on 2026-12-05 (tf-inkling on tensorfold, the three #452 construct
tasks, 2 samples each, `max_steps` 200, defaults only;
`bench/results/task-20261205-173124.json`, table in #455):

- tensorfold honors the standard field for inkling: `reasoning_effort:
  "none"` and `chat_template_kwargs.enable_thinking: false` both log
  `thinking=False`. In the run, exactly the 10 summary calls did; the
  1,181 main-loop calls stayed `thinking=True`.
- Refused summaries went from 8 to 0, and compactions short of target from
  8 to 0. Time spent compacting went from 522 s to 163 s across the three
  tasks (mean of the two samples), and summary output tokens from 122k to 38k.
- Pass rate didn't move in kind (2/3 before, 3/6 after). The failures are the
  `cli.rs` ratchet and the 200-step cap (#452), not compaction.
