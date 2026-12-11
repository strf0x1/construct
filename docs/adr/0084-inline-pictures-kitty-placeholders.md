# 0084 — Inline pictures through kitty Unicode placeholders

Status: accepted, 2026-12-11. Display only: no image reaches a model yet.

## Context

Some agent TUIs (OMP among them) draw a picture inline when a tool touches
one: a screenshot, a generated image, a PNG the agent read. Terminals
take pictures over three protocols: kitty graphics, iTerm2's OSC 1337,
and SIXEL. construct's TUI is ratatui: a cell buffer diffed frame to
frame, with `motion` effects recoloring cells after the frame is laid out.
A protocol that paints pixels over a region sits outside that buffer, so
every scroll, diff and effect would have to know about it.

## Decision

1. **Kitty Unicode placeholders, nothing else, for now.** The picture's
   data goes to the terminal once under an id (`a=t`), with a virtual
   placement of `cols`×`rows` cells (`a=p,U=1`). The transcript then holds
   ordinary text cells of U+10EEEE whose foreground color is the id and
   whose combining marks are row and column. ratatui diffs, scrolls and
   clips them like any text, so nothing in the layout changes. Pixel
   protocols (SIXEL, iTerm2, direct kitty placements) are not drawn.
2. **Detected from the environment only.** `TERM_PROGRAM` in ghostty, tern,
   rex, rio or kitty; with no `TERM_PROGRAM`, `TERM=xterm-kitty`/
   `xterm-ghostty` or `KITTY_WINDOW_ID`. Off under tmux or screen, and under
   `NO_COLOR` (crossterm would drop the color that names the image).
   `CONSTRUCT_IMAGES=kitty|off` overrides. The cell size comes from the
   window ioctl (`crossterm::terminal::window_size`), so the first frame still
   waits on no terminal query. Anywhere else a tool block looks as it did.
3. **Motion never recolors a picture.** `picture::Shield` records the
   placeholder cells after the transcript is drawn and, once every effect
   has run, restores any that still hold their placeholder. An effect may
   hide a picture (wipe, clip, unfurl), never repoint it.
4. **A tool asks for a picture through its data.** `{"image": {path, mime,
   width, height}}` on `Output::data`; `read` sets it for an image file and
   tells the model what the file is (format, bytes, size) instead of
   refusing it as binary. Only PNG is drawn (what kitty takes as it is);
   the TUI reads the file itself when it first draws it. The front end says
   whether it draws pictures (`Agent::set_shows_images`, off by default), and
   only then does `read` tell the model the user sees the image: without it
   a model told only "its pixels are not sent" says the image cannot be shown.

## Consequences

- WezTerm, iTerm2, foot, xterm and the rest show no picture until a
  second protocol is added; its place is beside `picture/kitty.rs`.
- Pictures are not restored on resume (`--resume` rebuilds blocks from
  messages, not tool data).
- A model that can see images is separate work: an image content part,
  gated on the catalog's `images` flag, sent after the tool message as a
  user message on chat-completions providers.
