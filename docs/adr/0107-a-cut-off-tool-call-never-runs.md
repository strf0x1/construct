# 0107 — A cut-off tool call never runs, and only valid arguments go back

Status: accepted. 2026-12-29.

## Context

Argument repair (`repair::parse_args`) closes open strings and brackets, so
that a local model's slightly wrong JSON still runs. The agent ran every tool
call of a reply without looking at its finish reason. Together, a `write` that
hit the output limit halfway was closed, run and reported to the model as a
success, with half a file on disk.

The arguments alone cannot show a cut. A server that translates a model's own
call syntax into JSON may close the object itself when generation stops.

Separately, a malformed call was sent back verbatim on every later request.
llama.cpp parses the arguments of every earlier call when the chat template
takes them as objects (`func_args_not_string` in `common/chat.cpp`) and throws
on bad JSON, so one bad call can fail the rest of the session.

## Decision

- When a reply was cut off, its last tool call is refused, even if its
  arguments parse. Earlier calls in the reply were finished before the cut, and
  run. The refusal is that call's tool message, says why, and is journaled as a
  `tool_end` with code `cut_off` (`agent/cutoff.rs`).
- A reply was cut off when its finish reason is `length`, when the stream ended
  with neither a finish reason nor `[DONE]`, or when it spent the whole
  `max_tokens` whatever reason the server gave.
- `Message::wire` sends tool-call arguments as a JSON object, always: valid ones
  byte for byte, malformed ones repaired, and ones past repair as `{}`. The
  journal keeps what the model wrote.
- `repair` is its own core module, because `llm` and `tools` both need it.

## Consequences

- A last call that was in fact complete when the limit hit is refused too, and
  costs one round. That is cheaper than a silently truncated file.
- A server that cuts a call off and reports a normal finish, with no
  `max_tokens` sent, is still not detected.
- A model that sent unparseable arguments sees `{}` in its history. The tool
  message beside it says the arguments were not valid JSON.
- Sessions journaled before this resume with valid arguments, because the
  change is on the wire and not in the journal.

## Evidence

- Reproduced on 2026-12-29 against a scripted endpoint: `out.py` was written
  up to `retu` and the model was told `created out.py (5 lines)`.
- One real case in the SWE-bench journals (issue #236, sympy-17630): a `bash`
  heredoc cut at 8,192 tokens was repaired and run.
- Tests in `crates/construct-dev/tests/stream.rs`:
  `a_call_cut_off_mid_argument_never_runs`,
  `malformed_arguments_never_go_back_on_the_wire`.
- The llama.cpp failure was read in its source (08dc1cea9), not run.
