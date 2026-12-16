---
id: files
status: verified
surfaces: [tui]
depends: [crates/construct-tui/src/overlays/files, crates/construct-tui/src/syntax.rs, crates/construct-tui/src/markdown.rs, crates/construct-tui/src/app/restore.rs]
verified_at: de4f3d99db07f1dbb1eb1b752fa5d7609016c20b
verified_deps: 664024133d5aba13
---
# Session files

`/files` lists the files created or edited during the current session (from its successful `edit` and `write` tool calls), newest first. Typing narrows the list by path, enter opens the highlighted file in a read-only viewer, and `ctrl-e` hands either the picker's selection or the open file to the user's external editor. The overlay never edits or embeds an editor.

## Sub-features

- `files-picker` `/files` opens a rounded `◆ files · session` box with a `filter files by path…` line, a count on the border, and rows showing the relative path plus its latest operation (`edited`, `created`, `rewrote`). Up/down, ctrl+p/n, page up/down, home/end move; typed text fuzzy-filters; ctrl+u clears; esc closes. An empty session shows `no files created or edited in this session yet`.
- `files-viewer` enter opens a scrollable read-only viewer. Markdown files (`md`, `markdown`, `mdx`) render through the existing markdown renderer: headings, lists, quotes, tables, inline code and fenced code blocks (fences highlighted with the shared highlighter). Code files get right-aligned line numbers and syntax colors from the shared stateful mini-lexer; `CONSTRUCT_CODE_BG` (and `NO_COLOR` / light `COLORFGBG`) controls the code fill. Lines wrap to the terminal width with hanging gutters. Up/down or j/k scroll a line, page up/down ten, home/end (or g/G) jump; esc returns to the picker.
- `files-bounds` reads are bounded (first 256 KiB and first 4000 lines) with a yellow `⚠ truncated` notice showing how much of the file is shown. NUL-containing or non-UTF-8 files are refused as `binary file` / `not valid UTF-8` with the byte size and `not shown`; missing or unreadable files show a clear error instead of failing the UI.
- `files-edit` `ctrl+e` in the picker or viewer launches `$VISUAL` / `$EDITOR` (first non-empty, shell-style words parsed), appending the file's absolute path and running in the workspace directory. Terminal editors (vim, nano, scripts, any unknown command) suspend the TUI (leave raw mode and the alternate screen), wait, restore the terminal and re-read the open file; GUI editors and openers (`code`, `open`, `xdg-open`, …) spawn detached. With neither variable set, macOS uses `open -t`, Linux `xdg-open`, Windows `cmd /C start`. The composer's existing `ctrl+e` is unchanged.

## How to get to it (user POV)

- In the TUI, after the model has created or edited files, type `/files` and press enter. Filter and press enter to read, or press `ctrl+e` to edit in your own editor.

## Done when

- The picker lists session edit/write targets newest first without duplicates; filtering and selection match the model picker.
- Markdown and code files render with the right styles, line numbers and `CONSTRUCT_CODE_BG` behavior; large and binary files show bounded/refused states.
- `ctrl-e` opens the configured editor, restores the TUI cleanly, and the viewer shows edited content on return.
- The unit tests, e2e test and recipe pass; release binary size growth stays minimal with no new dependencies.

## Driving it

Preconditions:

- Baseline build and a fresh home. Recipe: `.agents/skills/verify-construct/recipes/session-files`; the scripted model writes `notes.md` (markdown with heading, list, table, fence) and `src/lib.rs`, and `setup.sh` writes a fake terminal `$EDITOR` script that appends a comment to the selected file.

- **Picker and viewer.** Drive: `.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/session-files`. Expect: `/files` shows both files newest first, filtering selects `notes.md`, enter renders the heading/list/table without raw markdown markers, back to the picker then `src/lib.rs` shows numbered highlighted lines, and `ctrl+e` edits `src/lib.rs`, returns to the viewer with the new comment visible. Evidence includes `picker.png`, `markdown.png`, `code.png`, `editor-return.png` and a raw log with alternate-screen leave/enter.
- **Second view.** Drive: the recipe's `check.sh` (run automatically). Expect: the check confirms both tool calls in the journal, the markdown and Rust files on disk, and the fake editor's appended line in `src/lib.rs`.
- **Bounds and binary.** Drive: `cargo test -p construct-dev --test it files::`. Expect: the e2e test creates a large file and a binary file through the scripted model, open each through `/files`, and assert the truncated and refused notices appear without hanging.

## Gotchas

- The list comes only from successful `edit` and `write` tool calls in this session's journal; shell commands that touch files are not scanned.
- The viewer is a snapshot refreshed after `ctrl-e` and on reopen, not a live follower while the model keeps editing.
- The terminal-editor handoff blocks the TUI loop until the editor exits; GUI editors return immediately.
