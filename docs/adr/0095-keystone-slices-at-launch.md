# 0095 — Keystone slices at launch, and the splash has no exit

Status: accepted. 2026-12-15. Amends 0093.

## Context

The splash lab showed keystone's "drop + slice" take as one intro: the logo
drops in, lands with dust, and a beat later a blade cuts it on a diagonal,
the halves part and flicker out, and the splash rests without it. That take
is the one picked. The port in 0093 split it, on the implementer's call:
the drop stayed in the intro and the slice became an exit, played only when
the first message replaced the splash. Trying the v0.9.2 release by
launching it a few times, the person who picked it saw the drop and never
the slice, because the exit needs a message sent first.

Keeping the logo gone after the intro needs the splash to stop drawing the
title. A time can't decide when: motion's clock moves at most 100 ms a frame,
so after a stall it lags the wall clock and the title would vanish before the
blade. An effect that blanks the title forever would keep the frame loop
awake.

## Decision

- Keystone's intro is the lab's take: `drop` (0–1000 ms), the sheen, then at
  2100 ms `cut::slice` over the halo for 1100 ms, as one intro.
- `logo::Cut` is a flag the splash owns and hands every intro in `Stage`.
  The effect that takes the title sets it on its first frame, having copied
  the title, and plays that copy over blank cells from then on. While it is
  set, `App::splash` draws the title's rows blank; the layout does not move.
  A different logo drawn (the terminal shrank below keystone) resets it.
- The slice is held back with `fx::delay`, not `prolong_start`: the latter
  applies the effect during the wait, and the slice would take the title at
  once.
- The exit goes: `Logo::exit`, `motion::splash::{Kept, Exit}`, the keep and
  leave steps and `Target::Fixed`. Keystone was its only user and has
  nothing left to play once its intro ends. The first real block drops the
  splash's effects, as before 0093.
- With motion off nothing is cut: keystone's art shows and stays.

## Consequences

- Every launch that picks keystone shows the whole move, sent message or not.
- Keystone's splash rests with blank rows where the logo was; the tagline,
  rule, rows and hints keep their places. That is intended: the empty
  space is what sets keystone apart from the other logos, so don't bring
  the logo back after the cut.
- A future exit would need the keep-and-replay machinery back; it is in
  history at 5251e63.
- Another logo can leave the same way by taking `stage.cut` in its intro.

## Evidence

The lab's `variants/keystone.rs` take 4 (`drop + slice`, `ClearTitle` at
3200 ms). `logo::tests::keystone_lands_then_the_blade_cuts_it_and_the_halves_part_over_blank_cells_only`,
`every_intro_moves_then_settles_on_its_art_or_cuts_it_away`, and the
`splash-keystone` recipe: blade, parting halves and the rested splash in
frames, then a message that replaces it with nothing of the logo left.
