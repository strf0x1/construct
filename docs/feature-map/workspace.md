---
id: workspace
status: verified
surfaces: [tui]
depends: [crates/construct-tui/src/app/workspace.rs, crates/construct-tui/src/app/view.rs, crates/construct-tui/src/theme.rs]
verified_at: 2a1f5f372e51b326389f79b288d6140c4213b5d9
verified_deps: 07462261a7bd1fe0
---
# Workspace context

The row directly above the bottom status line shows where this session is working: `▸ ~/git/construct  ⎇ feat/ergonomics`. The directory is shortened with `~` for home and middle path components replaced by `…` when it does not fit, keeping the tail so two similarly named folders still read apart. The git branch comes from `.git/HEAD` (including a linked worktree's `.git` file), shown as `⎇ <branch>` or `⎇ @<short-sha>` when detached; outside a repository only the directory shows.

## Sub-features

- `workspace-cwd` the directory the session runs in is always visible above the status line, with `$HOME` as `~`.
- `workspace-branch` the checked-out git branch is shown beside the directory, including linked worktrees and detached HEAD.
- `workspace-fit` a long path keeps its tail with `…` and leaves room for the branch and counters.

## How to get to it (user POV)

- Start construct in any directory; watch the row above the bottom status line.

## Done when

- The row shows `▸` plus the working directory and, inside a repository, `⎇` plus the branch.
- The row never waits on git: it reads `.git/HEAD` and refreshes at most once a second when a frame draws.
- On a narrow terminal the directory shortens from the front and the branch/counters stay visible.

## Driving it

Preconditions:

- Baseline state; `setup.sh` makes `{work}` a git repository on `feat/workspace-context`. Model: one text reply `noted`. Recipe: `.agents/skills/verify-construct/recipes/workspace`.

- **Workspace row.** Drive: `wait "ask construct"`, `wait "▸"`, `wait "feat/workspace-context"`, `snap --style workspace`, `image {evidence}/workspace.png`. Expect: the row above the status line shows the path tail and branch.
- **Style.** Drive: `expect-style "▸" fg=#bb9af7`, `expect-style "feat/workspace-context" fg=#7dcfff`. Expect: pointer lavender, branch cyan.
- **Second view.** The recipe's `check.sh`. Drive: `.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/workspace`. Expect: `ok: workspace row shows the cwd tail and branch feat/workspace-context`.

## Gotchas

- The branch is read from `.git/HEAD` on the UI path (no git process): a repository with a custom `GIT_DIR` outside the tree is not followed.
- A branch update in another shell appears on the next drawn frame after a second.
- The row is hidden while a permission question panel is open.
