---
id: paste-blocks
status: verified
surfaces: [tui]
depends: [crates/construct-tui/src/pastes.rs, crates/construct-tui/src/composer/blocks.rs, crates/construct-tui/src/composer/line.rs, crates/construct-tui/src/composer/mod.rs, crates/construct-tui/src/transcript/block.rs, crates/construct-tui/src/app/paste.rs, crates/construct-tui/src/app/input.rs, crates/construct-tui/src/theme.rs]
verified_at: 2a1f5f372e51b326389f79b288d6140c4213b5d9
verified_deps: 85e514789ba60d7a
---
# Paste blocks

A large bracketed paste does not dump its whole body into the prompt field. It becomes a numbered `(#N)` chip with a filled background inside the composer, plus an attachment row `▌ (#N) pasted text · N lines · M chars` above the input. Editing moves over and deletes the chip as one unit; sending replaces each chip with the full pasted text for the model, while the transcript keeps the chip label in the user block. Small pastes stay plain text.

## Sub-features

- `paste-chip` a paste of at least 400 chars or 5 lines shows as a `(#N)` chip in the composer with a chip-styled background and an attachment indicator row.
- `paste-atomic-edit` left/right/backspace/delete cross or remove a chip as one unit; deleting the chip drops its attachment row.
- `paste-expand` Enter sends the full block text to the model and keeps the chip in the transcript; the chip label never reaches the model.
- `paste-history` history recall restores the chip and its block.

## How to get to it (user POV)

- Paste a large block into the prompt (bracketed paste, as a terminal sends it), then type around it and send.

## Done when

- The composer shows `Please review this: (#1) and summarize.` and the attachment row shows the line and character count; the pasted body is not drawn.
- The chip glyphs have accent foreground on the chip fill background.
- The first model request carries all pasted lines and no `(#1)` label.

## Driving it

Preconditions:

- Baseline state. Model: one text reply `summary received`. Recipe: `.agents/skills/verify-construct/recipes/paste-blocks`.

- **Composer chip.** Drive: `type "Please review this: "`, `paste "<8 lines>"`, `type " and summarize."`, `wait "(#1)"`, `wait "pasted text"`, `wait "8 lines"`, `snap --style chip`, `image {evidence}/paste-chip.png`. Expect: inline chip and attachment row, body absent.
- **Style.** Drive: `expect-style "(#1)" fg=#7aa2f7 bg=#24283b bold`. Expect: chip fills with the shared chip background.
- **Send.** Drive: `key enter`, `wait "summary received"`, `snap --style after`. Expect: chip in the transcript user block and the model's reply.
- **Second view.** The recipe's `check.sh`. Drive: `.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/paste-blocks`. Expect: `ok: large paste shown as (#1) chip and sent in full` — the request carries the first and last lines, no label.

## Gotchas

- The composer chip is one unbreakable unit when wrapping; `(#10)` is wider than `(#1)` and wraps before the chip rather than splitting it.
- Session restore replays the journal's full user text, so a restored session shows the body rather than a chip.
