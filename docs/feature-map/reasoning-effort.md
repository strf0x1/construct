---
id: reasoning-effort
status: built
surfaces: [tui]
depends: [crates/construct-tui/src/app/commands.rs, crates/construct-core/src/agent/request.rs, crates/construct-core/src/llm/dialect.rs]
---
# Reasoning effort

`/effort` sets how hard a reasoning model thinks on this session's turns (ADR 0082): `none`, `low`, `medium`, `high`, or `default`, which goes back to the provider's `reasoning_effort` (send nothing unless one is set). The change applies from the next request on, a notice says `reasoning effort → high`, and the journal records it in a `model` row with `effort`, so a resumed session asks for the same level. `/model` keeps the level. Compaction summaries keep `[compaction] reasoning_effort` whatever `/effort` says.

## Sub-features

- `effort-show` `/effort` with no level prints `reasoning effort: <level>` (`default (the provider's setting)` when unset) and `usage: /effort default|none|low|medium|high`.
- `effort-set` `/effort high` sends `reasoning_effort: "high"` on the main loop's requests, or `reasoning: { effort }` to OpenRouter, or the template switch where `template_thinking` is on (ADR 0082). A name it does not know prints `not a level: <name>` and changes nothing.
- `effort-resume` the session's last `model` row holds the level; resuming it, in the TUI or headless, asks for that level again.

## How to get to it (user POV)

- Type `/effort high` in the TUI (it is also in the `/` palette); `/effort default` undoes it.

## Done when

- After `/effort high` the next request carries the level, the `model` journal row has `effort: "high"`, and a resumed session's request carries it too.

## Driving it

Preconditions:

- A config with a scripted endpoint and learning off; no recipe yet.

- **Show, reject, set.** Drive: `wait "ask construct"`, `type /effort`, `wait "▸ /effort"`, `key enter`, `wait "reasoning effort: default (the provider's setting)"`, `type /effort hard`, `gone "▸"`, `key enter`, `wait "not a level: hard"`, `type /effort high`, `gone "▸"`, `key enter`, `wait "reasoning effort → high"`, `type /effort high`, `gone "▸"`, `key enter`, `wait "reasoning effort is already high"`, `type hello`, `key enter`. Expect: one request with `reasoning_effort: "high"`.
- Contract: `crates/construct-dev/tests/slash.rs` (`effort_sets_the_turns_reasoning_and_resume_keeps_it`, which also resumes headless and checks the second request and the `model` row), `crates/construct-dev/tests/compaction.rs` (summaries keep their own effort).

## Gotchas

- Wait for the `/` palette before enter: `wait "▸ /effort"` for the bare command (enter runs it), `gone "▸"` once a level is typed. A key sent before the palette has drawn can land on the empty composer.
