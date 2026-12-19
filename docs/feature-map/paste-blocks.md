---
id: paste-blocks
status: verified
surfaces: [tui]
depends: [crates/construct-tui/src/pastes.rs, crates/construct-tui/src/composer/blocks.rs, crates/construct-tui/src/composer/line.rs, crates/construct-tui/src/composer/mod.rs, crates/construct-tui/src/transcript/block.rs, crates/construct-tui/src/app/paste.rs, crates/construct-tui/src/app/input.rs, crates/construct-tui/src/theme.rs, crates/construct-core/src/agent/user_turn.rs]
verified_at: f210995b24563728b3d556e168947f5471f93ab9
verified_deps: 35eba7641155faaa
---
# Paste blocks and image attachments

A large bracketed paste does not dump its whole body into the prompt field. It becomes a numbered attachment block `#N` — bold dark ink on a filled palette color (blue, lavender, cyan, green, amber, orange by number) with a matching `▌` attachment row above the input (`▌ #1 pasted text · N lines · M chars`). Pressing `ctrl+v` attaches a clipboard image the same way as `▌ #2 image · PNG · 12.3 KB`, inserted at the cursor. Editing moves over and deletes a block as one unit; sending replaces each block with numbered text in place for the model — `[Attachment #1: pasted text] … [/Attachment #1]` or `[Attachment #2: image]`, with image bytes in the order their markers appear — while the transcript keeps the colored blocks. Small text pastes stay plain text.

## Sub-features

- `paste-chip` a paste of at least 400 chars or 5 lines shows as a filled `#N` palette block in the composer with a matching attachment row; blocks differ by color and keep readable contrast.
- `paste-image` `ctrl+v` reads a clipboard image and attaches it as a numbered block at the cursor in the same prompt order; a vision-tagged model receives its marker and pixels in that order on the first turn (even before any request), while a non-vision model gets the marker plus a reminder that its pixels were not sent.
- `paste-atomic-edit` left/right/backspace/delete cross or remove a block as one unit; deleting the block drops its attachment row.
- `paste-expand` Enter sends the numbered attachment text (and image bytes) in prompt order and keeps the blocks in the transcript; old `(#N)` labels never reach the model.
- `paste-history` history recall restores the blocks and their attachments.

## How to get to it (user POV)

- Paste a large block into the prompt (bracketed paste), press `ctrl+v` with an image on the clipboard, type around the blocks, then send.

## Done when

- The composer shows `Please review this: #1 and then this: #2 and summarize.` with `#1` blue and `#2` lavender blocks and attachment rows showing counts; the pasted bodies are not drawn.
- The model request contains `[Attachment #1: pasted text]` before the first body, the typed middle text, then `[Attachment #2: pasted text]` before the second body, and the typed suffix after it.
- An attached image shows a numbered image row and the model sees its marker and image part in prompt order.

## Driving it

Preconditions:

- Baseline state. Model: one text reply `summary received`. Recipe: `.agents/skills/verify-construct/recipes/paste-blocks`.

- **Composer blocks.** Drive: `type "Please review this: "`, `paste "<8 lines>"`, `type " and then this: "`, `paste "<6 lines>"`, `type " and summarize."`, `wait "#1"`, `wait "#2"`, `wait "8 lines"`, `wait "6 lines"`, `snap --style chip`, `image {evidence}/paste-chip.png`. Expect: two filled blocks inline and two attachment rows, bodies absent.
- **Style.** Drive: `expect-style "#1" fg=#1a1b26 bg=#7aa2f7 bold`, `expect-style "#2" fg=#1a1b26 bg=#bb9af7 bold`. Expect: distinct palette fills with dark ink.
- **Send.** Drive: `key enter`, `wait "summary received"`, `snap --style after`. Expect: the two blocks in the transcript user block and the model's reply.
- **Second view.** The recipe's `check.sh`. Drive: `.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/paste-blocks`. Expect: `ok: two numbered pasted blocks shown as color blocks and sent in prompt order` — the request carries both tags in order and no old label.
Image ordering is covered by the composer unit test `pasted_images_are_numbered_with_text_blocks_in_prompt_order`: it attaches a clipboard image before a text block and pins the `#1`/`#2` marker order and image vector. The pty recipe cannot own the system clipboard, so `ctrl+v` is not scripted there.

## Gotchas

- A `#N` block is one unbreakable unit when wrapping; `#10` is wider than `#1` and wraps before the block.
- The palette cycles every six attachments; colors remain contrasting but repeat by number mod six.
- Session restore replays the journal's full user text, so a restored session shows the body rather than a block.
- `ctrl+v` listens to the system clipboard (arboard) and requires an X/Wayland clipboard or macOS pasteboard; over SSH only the remote clipboard is read.
- A text-only clipboard leaves no attachment and shows `there is no image on the clipboard`; the first-turn vision tag comes from the selected model catalog, not from the previous request's tool context.
