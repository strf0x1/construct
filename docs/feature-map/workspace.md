---
id: workspace
status: verified
surfaces: [tui]
depends: [crates/construct-tui/src/app/branch.rs, crates/construct-tui/src/app/status.rs, crates/construct-tui/src/theme.rs]
verified_at: f210995b24563728b3d556e168947f5471f93ab9
verified_deps: 602a8944aec9dd53
---
# Workspace branch

The git branch checked out in the session's working directory is centered on the bottom status line, between the model on the left and the billing/token counters on the right: `◆ openrouter/free    ⎇ feat/ergonomics    billed ↑2.3k ↓10 · cache 0%`. The working directory is not drawn. The branch comes from `.git/HEAD` (including a linked worktree's `.git` file), shown as `⎇ <branch>` in cyan or `⎇ @<short-sha>` when detached, and is omitted outside a repository.

## Sub-features

- `workspace-branch` the checked-out git branch is shown on the status line, including linked worktrees and detached HEAD.
- `workspace-center` the branch sits centered in the gap between the model and the right-hand billing/counters; long branch names shorten with `…` before they crowd either side.
- `workspace-refresh` `.git/HEAD` is re-read at most once a second on a drawn frame, without spawning git.

## How to get to it (user POV)

- Start construct inside a git repository and look at the bottom status line.

## Done when

- The bottom bottom line shows the model, `⎇ <branch>` in the middle, and billing/counters on the right.
- No separate working-directory row is drawn.
- A checkout in another shell updates the branch on the next drawn frame after a second.

## Driving it

Preconditions:

- Baseline state; `setup.sh` makes `{work}` a git repository on `feat/workspace-context`. Model: one text reply `noted`. Recipe: `.agents/skills/verify-construct/recipes/workspace`.

- **Status line.** Drive: `wait "ask construct"`, `wait "feat/workspace-context"`, `wait "billed ↑"`, `snap --style workspace`, `image {evidence}/workspace.png`. Expect: model left, branch centered, billing right, and no cwd row.
- **Style.** Drive: `expect-style "⎇" fg=#464c66`, `expect-style "feat/workspace-context" fg=#7dcfff`. Expect: faint glyph and cyan branch name.
- **Second view.** The recipe's `check.sh`. Drive: `.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/workspace`. Expect: `ok: status line shows model, centered branch feat/workspace-context and billing`.

## Gotchas

- The branch is read from `.git/HEAD` on the UI path (no git process): a repository with a custom `GIT_DIR` outside the tree is not followed.
- A branch update in another shell appears on the next drawn frame after a second.
- The model keeps its full name; a long branch shrinks into the middle gap instead.
