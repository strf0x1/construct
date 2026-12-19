---
id: composer
status: verified
surfaces: [tui]
depends: [crates/construct-tui/src/composer/line.rs, crates/construct-tui/src/composer/mod.rs, crates/construct-tui/src/app/view.rs, crates/construct-tui/src/app/mouse.rs]
verified_at: 2a1f5f372e51b326389f79b288d6140c4213b5d9
verified_deps: afce5693ca467213
---
# Prompt composer

The prompt wraps under its sigil to the terminal width. A large paste does not
spill across the screen: the composer shows at most four rows, with a
`rows A-B/N · wheel to scroll` indicator when it overflows, and the wheel over
the field scrolls it. Editing brings the cursor back into view, and a short
terminal shrinks the viewport so the activity line, rule and status line stay
on screen.

## Sub-features

- `composer-wrap` the prompt wraps under its sigil to the terminal width, with continuation rows indented to match.
- `composer-viewport` a large paste is capped at four rows (three content rows plus an indicator); the wheel over the field scrolls earlier rows, and cursor movement or editing follows the cursor.
- `composer-short` on a short terminal the composer shrinks to fit above the status line instead of pushing the chrome off screen.

## How to get to it (user POV)

- Paste or type a large body of text into the prompt, in regular chat or focused peer mode; the field stays bounded and scrolls with the wheel.

## Done when

- The pasted text wraps inside the width and shows at most three content rows with a `rows A-B/N · wheel to scroll` indicator.
- The wheel over the composer reveals earlier text; `ctrl-a`/`ctrl-e` bring the start/end of the prompt into view.
- On an 8-row terminal the status line and indicator are still visible.

## Driving it

Preconditions:

- Baseline state. Type 200 numbered tokens into the composer at 100x30, then resize to 100x8. Recipe: `.agents/skills/verify-construct/recipes/large-paste`.

- **Pasted.** Drive: `type z001 … z200`, `wait "wheel to scroll"`. Expect: `z200` on screen, `z001` scrolled off, at most three content rows and the status line visible.
- **Cursor.** Drive: `key ctrl-a`, `wait "› z001"`, `key ctrl-e`, `wait "z200"`. Expect: the viewport follows the cursor to the start and then the end.
- **Short.** Drive: `resize 100 8`. Expect: `openrouter/free` and `wheel to scroll` still on screen.
- **Second view.** The recipe's `check.sh`. Drive: `.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/large-paste`. Expect: `ok: the large prompt stays in a bounded, scrollable composer and the status line survives a short terminal`.

## Gotchas

- The wheel is tested by `crates/construct-dev/tests/composer.rs` with a raw SGR wheel event; the drive script has no wheel command, so this recipe drives the viewport with cursor movement.
