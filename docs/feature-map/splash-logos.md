---
id: splash-logos
status: verified
surfaces: [tui]
depends: [crates/construct-tui/src/logo, crates/construct-tui/src/motion/splash.rs, crates/construct-tui/src/motion/mod.rs, crates/construct-tui/src/app/splash]
verified_at: f712f883d1
verified_deps: d27603209218a67b
---
# Splash logos

The splash rotates its logo: each launch picks one of `classic`, `keystone`, `assembly` and `cube` at random, and `CONSTRUCT_SPLASH=<name>` pins one (ADR 0093). Each logo has its own intro with motion on; with `CONSTRUCT_MOTION=off` its art shows at once. A logo too wide for the terminal falls back to `classic`, then to `◆ construct`. The classic logo and its beam intro are [splash-motion](./splash-motion.md).

Under every logo, the tagline shows what this home has learned once there is something: `◆ 1 skill learned · 2 things remembered · new: release-notes`. It counts the skills the agent wrote and the entries memory keeps, and names a skill written in the last week, in the fullest form that fits the terminal. With motion on it first comes in as the claim, `◆ lean · fast · learns as it goes`, holds, then decodes column by column into the counts, and the new ◆ glints. A fresh home keeps the claim. Only counts and a skill name reach the screen; a memory's text never does.

- **keystone**: the geometric capitals in half-block pixels (53 columns). It drops in from the top with a faint trail, lands with a bounce, a white flash along its base and a puff of braille dust on the row under it; the tagline beams in and the rule grows from its middle. A beat later a blade streaks up through the logo on a `╱`, the cut glows, the halves slide apart along it and flicker out, never over the rest of the splash, and the splash rests without the logo, everything else where it was (ADR 0095).
- **assembly**: the same letters doubled by Scale2x into a braille dot matrix. Its dots start loose around the logo and converge on the word left to right, each flaring as it lands; the tagline decodes in, letters flickering through noise.
- **cube**: an isometric braille cube beside the keystone wordmark (69 columns). The cube turns in as a cyan wireframe, sets down and fills solid from the bottom, its top face the status bar's ◆; the wordmark beams in beside it and the tagline types out behind a lavender caret.

## Sub-features

- `splash-logos-rotate` a launch picks a logo; `CONSTRUCT_SPLASH` pins one.
- `splash-keystone` drop, bounce and dust in; then blade, part and flicker out, and the logo stays gone.
- `splash-assembly` dots converge on the wordmark; the tagline decodes.
- `splash-cube` wireframe cube turns in and fills; wordmark beams in; tagline types.
- `splash-learned` the tagline's claim turns into what was learned.

## How to get to it (user POV)

- Start `construct` with no arguments; set `CONSTRUCT_SPLASH=keystone` (or `assembly`, `cube`, `classic`) to see one in particular.
- For the learned tagline, start it in a home where a session has saved a memory or written a skill.

## Done when

- keystone: a frame catches the logo above where it rests and one catches dust under it; landed, its first row reads `▄▀▀▀▀ ▄▀▀▀▄ █▄  █ ▄▀▀▀▀ ▀▀█▀▀ █▀▀▀▄ █   █ ▄▀▀▀▀ ▀▀█▀▀`; then, with no message sent, a frame shows `╱` and one the logo in pieces, and at rest nothing of it is on screen while the tagline sits on the row it had and the hints and model show; a message then replaces the splash with nothing of the logo over the turn, and the journal holds the message.
- assembly: a frame shows braille dots with the wordmark not yet whole; settled, its first row reads `⣴⠟⠛⠛⠛ ⣴⠟⠛⠻⣦ ⣿⣦⡀ ⣿ ⣴⠛⠛⠛⠛ ⠛⠻⣿⠟⠛ ⣾⠟⠛⠻⣦ ⣿   ⣿ ⣴⠟⠛⠛⠛ ⠛⠻⣿⠟⠛` and the tagline is whole.
- cube: a frame shows wireframe dots in `fg=#9ed8ff` and one the typing caret `▍` after the ◆; settled, a row holds braille then the wordmark's first row.
- learned: a frame shows the claim, a later one the tagline half decoded, and the settled one reads `◆ 1 skill learned · 2 things remembered · new: release-notes`, counted from the home's `skills/.usage.json` and `memory/USER.md` as the teaching run left them, with no memory's text on screen.
- Every keystone, assembly and cube recipe's `trace.log` puts the first frame under 100 ms.

## Driving it

Preconditions:

- Baseline state, motion on, the logo pinned. Recipes: `.agents/skills/verify-construct/recipes/splash-keystone`, `.agents/skills/verify-construct/recipes/splash-assembly`, `.agents/skills/verify-construct/recipes/splash-cube`; each `drive.env` sets `CONSTRUCT_MOTION=on`, `CONSTRUCT_TRACE=1` and `CONSTRUCT_SPLASH`, and each `setup.sh` turns learning off.
- A home that learned something. Recipe: `.agents/skills/verify-construct/recipes/splash-learned`; its `setup.sh` runs a real `construct run` against its own scripted model that saves two memories and writes `release-notes` through the memory and skill tools, then stops that endpoint.

- **keystone.** Drive: `wait "ask construct"`, snaps `s-1` … `s-12` through the fall and landing, `landed`, `wait "╱"`, snaps `x-1` … `x-4` through the cut, `rest`, then `type hello`, `key enter`, and `after` once the reply shows. Expect: `ok: keystone fell …, dust on landing …, landed whole; the blade cut it (…), the halves parted (…) and the splash rested without it, tagline and hints in place; the message replaced it cleanly; journal has the message`.
- **assembly.** Drive: snaps `s-1` … `s-4`, then `settled`. Expect: `ok: dots loose in …, converged on the whole wordmark, tagline decoded, hints in`.
- **cube.** Drive: snaps `s-1` … `s-5`, then `settled`. Expect: `ok: wireframe in …, caret typing in …, settled into the lockup with the tagline and hints`.
- **learned.** Drive: `wait "ask construct"`, snap `claim`, snaps `t-1` … `t-6` through the turn, then `turned`. Expect: `ok: the claim showed, turned (… caught it mid-decode) into '◆ 1 skill learned · 2 things remembered · new: release-notes', counted from the real stores; no memory text on screen`.
- **Second view.** Drive: `.agents/skills/verify-construct/scripts/drive.sh` with each recipe; its `check.sh` reads `$CONSTRUCT_HOME/trace.log`, and keystone's also reads `journal.txt`. Expect: `first frame at …ms (trace.log)` under 100 ms for each, and keystone's `journal has the message`.

## Gotchas

- The verify harness (`drive.sh`) and the e2e harness pin `CONSTRUCT_SPLASH=classic`, so earlier recipes and the golden snapshots see the logo they always did; a recipe for another logo names it in `drive.env`.
- `construct-dev drive` feeds the terminal parser bytes as they arrive and does not hold a synchronized update until it ends, so a snap taken while every row is moving can show half of one frame and half of the next. Checks look for their evidence across several snaps.
- `SKY` and `HALO` change height as the splash re-centers (the session row arrives mid-intro); effects find the title from the bottom of their rect (`logo::Inset`), which does not move.
- The verify and e2e harnesses start from a fresh home, so every other recipe and the golden snapshots see the claim; only a recipe that teaches first sees the counts.
- The cut is a flag the slice sets (`logo::Cut`), not a time: motion's clock lags the wall clock after a stall. A terminal shrunk below keystone's width draws `classic` and clears the flag, so that logo shows.
- A message sent before 2.1 s, or a `--resume` restoring blocks, drops the intro before the blade; nothing plays over the turn.
