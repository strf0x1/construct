# Proposal 9 — `construct doctor`: test the model, template and server together

Status: step 1 done (ADR 0108); step 2 done, with the cut-off probe from step 3
(ADR 0109); parallel calls, argument text and types from step 3 done (ADR 0110).
The silence probe, repeated tries, saved results and steps 4 and 5 are not started.
Written 2026-12-29.

Builds on ADR 0012 (dialects), 0027 (named providers), 0044 (reasoning round
trip), 0082 (effort) and 0107 (cut-off calls).

## Problem

What a local model sees and does depends on three things construct does not
control: the chat template that turns messages into text, the engine's parser
that turns the model's text back into `tool_calls`, and the engine's cache.
When one is wrong the server still answers 200, and the model just looks bad.

Construct already has settings for most of these faults
(`salvage_tool_calls`, `prefilled_think`, `reasoning`, `template_thinking`,
`idle_timeout`), but the user has to know which fault they have. And
`construct providers test` stops at "it replied and called `ping`".

## Command

```text
construct doctor [--model <provider>/<id>] [--json]
```

`providers test` stays the fast "is it up" check. The doctor is the slow "does
it work for an agent" check, and starts by running the same three steps.

```text
local/strata/qwen4-35b  llama.cpp b12590  template 3fa9c1
reasoning   WARN  past reasoning is dropped after any new user message
tools       ok    single, parallel, round trip
arguments   FAIL  "</tool_call>" inside a string ended the call early
cache       ok    94% of the prompt reused on turn 2, 0% after a changed prefix
limits      WARN  41 s of silence during a long call (idle_timeout is 120 s)

suggested, not written:
  [providers.local]
  salvage_tool_calls = true
```

Every probe ends as `ok`, `WARN`, `FAIL` or `unknown`. `unknown` is a real
result: a server that reports no usage cannot be judged on its cache.

## Probes

Two rules. Probe through `llm::Client`, with construct's own system prompt and
tool definitions, so that the request tested is the one a session sends. And
prefer facts the server states over what the model says: a weak model must not
fail a template check.

**Template** (compares `usage.prompt_tokens` of two requests with a small
`max_tokens`, so it does not depend on the model's answer):

| Probe | How | Fault |
|---|---|---|
| Reasoning echoed | the same conversation with and without a long reasoning field | equal counts: the template or server drops it |
| Reasoning after a nudge | the same pair, followed by a `<system-reminder>` user message | dropped only now: each nudge also breaks the cached prefix |
| Tool calls in history | with and without long call arguments | the model cannot see what it already did |
| Late messages | a user message straight after a tool result, and two in a row | a 4xx/5xx from a template that raises |

Where the server is llama.cpp, `/apply-template` returns the rendered prompt,
which replaces the comparison with a direct look.

**Parser** (needs the model to cooperate, so each runs 3 times and reports
`n/3`):

| Probe | Fault |
|---|---|
| One call, two parallel calls, a round trip | leaked markup, second call lost, call repeated instead of answered |
| A `write` whose content holds quotes, newlines, braces and `<tool_call>` text | escaping, early end |
| A call with a tiny `max_tokens` | cut off but not reported as `length` (the gap ADR 0107 leaves) |

**Runtime:**

| Probe | Fault |
|---|---|
| Three growing turns, then a changed first line as the control | no prefix reuse |
| Longest gap between chunks during a long call | a buffering engine that `idle_timeout` would cut |
| Effort `none`, then `high` | the thinking switch is ignored |

The parser, round-trip and cache probes come from the `local-coder-overclock`
skill's `coder_audit.py`, including its deliberate cache-bust control.

## Results

One JSON file per endpoint and model under `$CONSTRUCT_HOME`, with the date, the
construct version and a fingerprint: from `/props`, a hash of `chat_template`
and `build_info`; elsewhere, what `/models` states. A different fingerprint
marks the result stale.

The doctor prints the settings it suggests and does not write them. Applying
results automatically is a later step, once it is known how often they are right.

## Steps

1. **Per-model settings.** `[models.<id>]` can override `reasoning`,
   `reasoning_effort`, `template_thinking`, `prefilled_think`,
   `salvage_tool_calls`, the sampling fields and `extra_body`. Without this a
   suggestion for one model changes every model behind a router. Done when two
   models on one provider send different `extra_body` in an e2e test.
2. **Template and cache probes.** Done when a scripted endpoint that drops
   reasoning is reported as such, and one that keeps it is not.
3. **Parser and runtime probes.** Done when each fault in the tables above has a
   scripted endpoint that produces it, and the doctor names it.
4. **Survey.** Run it on the local models behind port 8000 and record the table.
   This decides what comes next: which faults are common enough to handle
   automatically, and whether `tool_choice` or a JSON schema is worth adding for
   retries.
5. **Use the result** (only if step 4 supports it). Show a stale or failing
   result in `/status`, then consider applying settings by default.

The probes and their verdicts live in `construct-core` as pure functions over
recorded replies; the binary only prints.

## Costs and risks

- On a router that loads models on demand, probing a model may unload the one in
  use. The doctor names the model before the first request and probes only one.
- A paid endpoint costs a few dozen small requests plus the cache probe's long
  prompt. Print the token total at the end.
- `prompt_tokens` may leave out cached tokens on some servers. The template
  probes first check that a longer message raises the count, and answer
  `unknown` if it does not.

## Open questions

- Should a nudge ride on the last tool message instead of a new `user` message,
  for templates that drop reasoning after one? Step 4 shows how many do.
- Is 3 tries enough to tell a flaky parser from a flaky model?
