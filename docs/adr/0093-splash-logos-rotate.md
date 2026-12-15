# 0093 — The splash rotates its logo, a logo may have an exit, and the tagline shows what was learned

Status: accepted. 2026-12-14. Amends 0065. Keystone's exit is amended by 0095 (it slices at launch; no logo has an exit).

## Context

The splash had one logo: `CONSTRUCT` in heavy box-drawing pipes, traced in
by a beam (0065). It read old-school; the N and R in pipes looked janky, and
after weeks of looking at it, one logo had worn thin. A lab mocked the
splash with the same libraries (ratatui 0.30, tachyonfx 0.25, crossterm
0.29) and tried three new logos, each with several motions, frame by frame:

- **keystone**: the same geometric capitals in half-block pixels (square
  pixels, solid strokes, `▄▀` rounded corners), 53 columns.
- **assembly**: those letters doubled by Scale2x into a braille dot matrix,
  ~900 dots that start loose and converge on the word.
- **cube**: a lockup, an isometric cube rendered in braille (a real 3D
  render: rotation, back-face culling, Lambert shading, seams) beside the
  keystone wordmark. At rest its top face is the ◆ the status bar uses.

All three were kept, with the classic one, and the motions chosen were:
keystone drops in from the top and, when the first turn arrives, is cut
diagonally and its halves part and flicker out; assembly converges; the
cube turns in as a wireframe and fills solid.

The tagline, "lean · fast · learns as it goes", claimed what construct
does without showing any of it. The lab tried a pool of rotating lines;
the one worth keeping showed the learning instead of claiming it.

0065 left two things this needed: one logo, fixed in `app/splash` and
`motion/splash.rs`; and "the first real block drops the intro", so nothing
could play as the splash leaves.

## Decision

- **A logo is data.** `crates/construct-tui/src/logo/` holds one file per
  logo: its art for a width (`None` if it does not fit), its intro (effects
  keyed by splash part), and optionally its exit. `LOGOS` lists them; adding
  one is a file and a line. `motion` never names a logo: the app hands it
  the drawn logo's intro on the first splash frame (`Motion::splash_intro`).
- **It rotates.** Each launch picks a logo at random from the clock.
  `CONSTRUCT_SPLASH=<name>` pins one (like `CONSTRUCT_MOTION`); the e2e
  harness and the verify recipes pin `classic`, so golden snapshots and
  earlier proofs hold. A logo too wide for the terminal falls back to
  `classic`, then to `◆ construct`, and the intro queued is the drawn one's.
- **The splash's parts include room to move:** `HALO` (the title plus a
  margin), `SKY` (everything above it), `EMBLEM`/`WORD` for a lockup and
  `MARK` (the tagline's ◆), beside the parts 0065 had.
- **A logo may have an exit.** Once its intro has run out, motion keeps the
  splash as drawn; when a block replaces it, the exit plays that copy over
  the new frame on blank cells only, the way an answered permission panel's
  ghost does. No layout moves and nothing waits. A block that arrives while
  the intro runs (a `--resume` restores right after the first frame) still
  drops the intro, and no exit plays.
- **The tagline shows what was learned.** After the first frame, a thread
  counts the skills the agent wrote (`skills::AGENT`, so a skill copied in
  by hand does not count) and the entries memory keeps, in the libraries
  and stores the launch directory reaches. Once anything is counted, the
  tagline reads `◆ 7 skills learned · 23 things remembered`, naming a skill
  written in the last week (`new: release-notes`), in the fullest form that
  fits. With motion on, the claim comes in as the logo's tagline entrance
  and holds for 650 ms, then decodes column by column into the counts
  (`logo::turn`). The turn is queued before the intro's effects, so any
  logo's entrance reveals the claim it shows. A fresh home keeps the claim.
  Only counts and a skill's name reach the screen, never a memory's text,
  since a splash is often on a shared screen.
- Every effect stays within 0065: glyphs and foreground colors only, never
  a background; the first frame waits on nothing.

## Consequences

- A splash differs between launches, so a screenshot or recipe that cares
  which logo it sees must pin one.
- Logos stay cheap to add and to remove; a logo nobody likes is one line.
- The exit pattern (keep, then play over what replaced it) is open to any
  logo; only keystone uses it today.
- Braille and half blocks render through the terminal's font: braille dot
  size varies, so assembly and the cube look finer or coarser per font.
- The tagline is no longer fixed: golden snapshots see the claim only
  because the harness's home is fresh. The counts are taken once a launch;
  a skill learned during it shows next launch.
- Revisit if a config key for the logo is wanted (today it is env only), or
  if a rotation that avoids repeating the last logo earns persisted state.

## Evidence

A lab (a standalone crate mocking the splash, outside the workspace) and
its frame-by-frame filmstrips; `logo::tests::every_intro_moves_then_settles_on_its_art`; the
`splash-logos` recipes (`docs/feature-map/splash-logos.md`), including
`splash-learned`, whose home a real `construct run` taught through the
memory and skill tools; the e2e
`splash::the_tagline_shows_what_was_learned_once_there_is_something`.
