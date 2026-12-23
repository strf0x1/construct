---
id: edit-view
status: verified
surfaces: [tui]
depends: [crates/construct-core/src/tools/builtin/edit/mod.rs, crates/construct-tui/src/transcript, crates/construct-tui/src/app/mouse.rs, crates/construct-tui/src/app/activity.rs, crates/construct-tui/src/overlays/inspector, crates/construct-tui/src/markdown.rs, crates/construct-tui/src/theme.rs]
verified_at: 83739b082115c75ae36c45f4e213419627e1174f
verified_deps: fc7be4dfe8bfdd22
---
# Reviewing edits

Finished edits fold down to a path, change counts and a disclosure arrow. Open an edit to read the patch as it was made, even after later edits to that file.

![Two expanded patches with line numbers, changed rows and surrounding context](./images/edit-view/expanded.png)

[Collapsed headers](./images/edit-view/collapsed.png) · [Inspector](./images/edit-view/inspector.png)

## Sub-features

- `edit-hunks` shows old line numbers on removals, new numbers elsewhere, and up to three lines of context on either side.
- `edit-toggle` opens one edit or all edits in the transcript.
- `inline-code` gives code in prose a tight lavender chip.

## How to get to it (user POV)

Click a finished edit header or the edit totals above the input when idle. Alt+O expands all tools. Ctrl+O opens the inspector, where Enter pins one call.

## Done when

An individual click shows only that edit. The totals open and close all edits together. The inspector shows the same numbered changes. The model still receives a compact result.

## Driving it

Preconditions:

- Baseline build and a fresh construct home. Recipe: `.agents/skills/verify-construct/recipes/edit-view`; its setup creates a TOML file and a Rust source file.

- **One edit.** Drive: click `config.toml`. Expect: line 4 changes from orange to lavender and the Rust change stays folded.
- **All edits.** Drive: click `2 edits`. Expect: both patches with syntax colors, green additions and rose removals. Click again to fold.
- **Inspector.** Drive: press Ctrl+O. Expect: the Rust change with its line numbers.
- **Second view.** Drive: run the recipe's `check.sh`. Expect: both files changed, both previews in the journal and mouse reporting turned on then off.

The [layout comparison](./images/edit-view/layouts.png) shows how the open gutter saves two rows per patch. The [inline code comparison](./images/edit-view/chips.png) shows lavender, cyan and ice against the same prose.

## Gotchas

- Hold Shift to select text in terminals that support it during mouse reporting. Set `CONSTRUCT_EDIT_MOUSE=off` for native selection throughout.
- `CONSTRUCT_CODE_BG=off`, `NO_COLOR` or a light `COLORFGBG` background (7 or 15) disables the new fills. Code in prose is underlined.
- Old journal entries without hunk offsets show the original unnumbered patch. A preview stops at 400 source lines or 32 KiB and marks truncation. Counts cover the entire change.
