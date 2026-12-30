# 0109 — The doctor judges what the server states, and only suggests

Status: accepted. 2026-12-30. Step 2 of proposal 9.

## Context

A chat template, a tool-call parser or a cache can be wrong while every request
answers 200. The obvious test is to ask the model: hide a word in its past
reasoning and see if it can repeat it. That mixes two questions, because a weak
model fails it on a perfect template.

## Decision

- `construct doctor` (`construct-core::doctor`) sends pairs of conversations
  that differ by one long text and compares `usage.prompt_tokens`. A control
  puts the same text in a user message. The text arrived if it added at least
  half of what the control added.
- Verdicts are pure functions (`doctor/verdict.rs`). When the server's numbers
  cannot settle a question the verdict is `unknown`, never `ok`. The cache is
  believed only if a changed first line makes it miss.
- Requests go through `llm::Client` with the model's own settings, except that
  reasoning is always sent back, since that is what is being tested.
- It prints suggested settings for the model's entry (ADR 0108) and writes
  nothing. A `FAIL` exits nonzero. A `WARN` does not.
- `providers test` stays the quick check that a server is up.

## Consequences

- The template probes use a small tool of their own and not the session's
  prompt and tools, which the proposal asked for. Faults that depend on real
  tool schemas are left to the parser probes of step 3.
- The cut-off probe needs the model to make a long call, so it can end
  `unknown`.
- A server whose counts leave out cached tokens, or that reports no usage, gets
  `unknown` for the template and the cache.
- Results are not saved yet, so nothing marks one stale after an engine update.

## Evidence

Run on 2026-12-30 against two local servers behind one router:

| Probe | `qengine/qwen4-35b-a3b-kf4-197k` | `maya/mistral-5-nano-iq3s` |
|---|---|---|
| thinking | ok | WARN: cannot be turned off |
| history, reasoning | ok | ok |
| cut-off | WARN: reported as finished | ok |
| cache | 100% reused | 99% reused |
| cost | 13 requests, 11.6k in, 1.1k out | 14 requests, 8.6k in, 1.0k out |

- qengine closed the JSON of a `write` cut at 700 tokens and finished it with
  `tool_calls`. This is the case ADR 0107 cannot see without `max_tokens`,
  hence the suggestion to set it.
- Both servers answer 400 to a past tool call with malformed arguments. ADR 0107
  had only read of that in llama.cpp's source.
- `crates/construct-dev/tests/doctor.rs` runs the command against a server with
  each fault, and one with none.
