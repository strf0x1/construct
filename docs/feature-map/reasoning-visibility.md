---
id: reasoning-visibility
status: built
surfaces: [tui]
depends: [crates/construct-core/src/config/tui.rs, crates/construct-core/src/config.rs, crates/construct-core/src/llm/stream.rs, crates/construct-tui/src/transcript/block.rs, crates/construct-tui/src/transcript/mod.rs, crates/construct-tui/src/transcript/tool.rs, crates/construct-tui/src/app/commands.rs, crates/construct-tui/src/app/input.rs, crates/construct-tui/src/app/mod.rs, crates/construct-tui/src/help.rs, crates/construct-dev/tests/reasoning.rs]
---
# Reasoning visibility

The TUI controls how much of the model's reasoning (`<think>` text, `reasoning_content`, OpenRouter's `reasoning_details`) it shows in the transcript. The default `summary` keeps the thought chatter out of the transcript: a `✻ thinking` indicator while the model thinks, one faint `✻ thought for X.Xs` line once it settles. `[tui] reasoning` sets the startup level and `alt-t` or `/thinking` changes it mid-session, independently of the `alt+o` tool expansion. The thought is always kept in the journal and the ctrl+o inspector whatever the screen shows.

## Sub-features

- `reasoning-config` `[tui] reasoning = "hidden" | "summary" | "preview" | "expanded"` sets the startup mode; the default is `summary`. An unknown value fails to load the config.
- `reasoning-modes` `hidden` shows no reasoning; `summary` shows the indicator while streaming and one settled line; `preview` shows a 3-line rolling tail while streaming and one line settled; `expanded` shows the whole reasoning inline, settled or not.
- `reasoning-toggle` `alt-t`, or bare `/thinking`, hides reasoning or brings it back at the config's level; a toast reads `reasoning hidden` or `reasoning visible (<mode>)`.
- `reasoning-command` `/thinking <mode>` sets the level and posts `reasoning → <mode>`; an unknown name posts `not a mode: <name>` with usage and changes nothing.
- `reasoning-stream` OpenRouter's `reasoning_details` streams the thought as a reasoning delta, so the indicator and the modes behave as they do for `reasoning_content`; the echo back to the model stays the structured blocks (ADR 0044).

## How to get to it (user POV)

- Set `[tui] reasoning` in config.toml, or type `/thinking` in the TUI (it is also in the `/` palette), or press `alt-t`.

## Done when

- With the default the transcript shows a `✻ thought for` line and never the thought text; `alt-t` hides that line and brings it back; `/thinking expanded` shows the whole thought inline; the journal's assistant row still holds the thought.

## Driving it

Preconditions:

- Baseline state. The scripted model emits one `reasoning_content` thought, then the answer; learning off. Recipe: `.agents/skills/verify-construct/recipes/reasoning-visibility`; its `setup.sh` turns learning off and `serve.args` slows the stream.

- **Summary default, toggle, expand, hide.** Drive: `wait "ask construct"`, `type what is the answer`, `key enter`, `wait "the answer is 42"`, `settle 300`, `expect "thought for"`, `key alt-t`, `gone "thought for"`, `key alt-t`, `wait "thought for"`, `type /thinking expanded`, `gone "▸"`, `key enter`, `wait "pondering the answer quietly"`, `type /thinking hidden`, `gone "▸"`, `key enter`, `gone "pondering"`. Expect: the summary snap has the settled line and no thought text, the hidden snap has neither, the expanded snap has the whole thought.
- **Second view.** The recipe's `check.sh`. Drive: `.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/reasoning-visibility`. Expect: `ok: summary settles to a line without the text; alt-t and /thinking control it; the journal keeps the thought` — `journal.txt` holds the thought on the assistant row whatever the last screen showed.
- Contract: `crates/construct-dev/tests/reasoning.rs` (`reasoning_summary_hides_chatter_and_the_toggle_controls_it`, which also reads the thought back from the journal); render modes are unit-tested in `crates/construct-tui/src/transcript/block.rs`.

## Gotchas

- The thought settles as soon as the first text token arrives, so the running `✻ thinking` state is brief against the mock; the streaming render (the indicator alone in `summary`, the 3-line tail in `preview`) is proven by the `block.rs` unit tests, not by a snap.
- Wait for the `/` palette before enter: `wait "▸"` for a bare command, `gone "▸"` once a mode is typed. A key sent before the palette has drawn can land on the empty composer.