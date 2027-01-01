# 0110 — A call that stops inside a string never runs

Status: accepted. 2027-01-01. Extends ADR 0099 and ADR 0107.

## Context

ADR 0107 refuses the last call of a reply that was cut off, as told by its
finish reason or by `max_tokens`. Hy4.1 Flash on Strata showed a third way for
a call to end early. Hy4 writes an argument as `<arg_value:opensource>text
</arg_value:opensource>`. When a file's own text held that closing tag, the
argument ended there. The server sent JSON with its last string still open and
finished the reply with `stop`. Argument repair closed the string, `write` ran,
and the model was told `created a.txt (5 lines)` for a file of garbage.

The defusing of ADR 0099 exists to prevent this, but its list had neither the
argument tags that GLM and Hy4 use nor tags with a suffix.

## Decision

- Arguments whose last string is still open are never run, whatever the finish
  reason. Repair reports them as `RepairKind::OpenString`, and the catalog
  refuses them with code `bad_json`. Missing brackets, trailing commas and raw
  newlines are still repaired, because no text is missing there.
- `llm/markup.rs` also defuses `arg_key` and `arg_value` tags, and the think and
  tool-call tags with a suffix.
- `construct doctor` gains three checks that need the model to cooperate:
  `parallel`, `arguments` (text copied into a call) and `types`. They blame the
  server only for damage a parser does. A reply that merely differs from what
  was asked is `unknown`.

## Consequences

- A model that only ever forgets the closing quote now costs itself a round.
  The refusal says what was wrong.
- A server that closes the JSON itself after such a tag sends valid arguments
  with the rest of the text missing. Nothing shows that, so only the defusing
  helps, and only for a tag the model copies from its prompt. One it writes from
  its own knowledge still ends the call.
- The doctor reports a retyped argument and construct does not correct it.

## Evidence

- Reproduced on 2027-01-01 with `strata/hy4.1-flash-gsq-rco-iq2_xxs`, in every
  try, with and without thinking.
- `a_call_that_stops_inside_a_string_never_runs` in
  `crates/construct-dev/tests/stream.rs`; the faults in
  `crates/construct-dev/tests/doctor.rs`.
