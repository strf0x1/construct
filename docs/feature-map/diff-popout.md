---
id: diff-popout
status: verified
verified_at: 0a07bb7083
verified_deps: e269455750170699
surfaces: [tui]
depends: [crates/construct-tui/src/overlays/diff, crates/construct-tui/src/app/diff_cmd.rs, crates/construct-tui/src/transcript/edits.rs, crates/construct-tui/src/transcript/diff.rs, crates/construct-tui/src/app/view.rs, crates/construct-tui/src/app/input.rs, crates/construct-tui/src/app/commands.rs, crates/construct-tui/src/help.rs]
---
# Session diff popout

Every file edited this session, colorized and scrollable in one popout: right-docked on wide terminals, centered on narrow ones.

## Sub-features

- `diff-popout` shows every finished edit from the transcript, with per-file `+added −removed` counts and syntax-colored hunks.
- `diff-scroll` scrolls by line, page, home/end and jumps file to file with `Tab`/`]`, `BackTab`/`[`, or the mouse wheel.
- `diff-copy` copies the combined raw diff with `y`.

## How to get to it (user POV)

Type `/diff` or press `Alt+D` after an edit. `↑↓`/`jk` scroll, `Tab`/`]` jump to the next file, `y` copies the combined diff, `Esc`/`q`/`Alt+D` close it.

## Done when

`/diff` before any edit says so without a model call. After edits it shows `diff · 2 files` with both paths and changed lines; `Tab` jumps between files and `Alt+D` toggles it.

## Driving it

Recipe: `.agents/skills/verify-construct/recipes/diff-popout`. Its setup creates `src/calc.rs` and `config.toml`; the scripted model edits both. Drive: `/diff` (empty notice), the edit turn, `/diff` again at 130×38, `Tab`, `Esc`, `Alt+D` reopen at 84×30, then `q`. Check: both files edited and both previews in the journal.

## Gotchas

- The popout reads only edits already recorded in the transcript; it does not re-run `git diff`, so unrecorded or external changes do not appear.
- On wide terminals it docks to the right and the transcript stays visible; below 100 columns it becomes a centered modal.
