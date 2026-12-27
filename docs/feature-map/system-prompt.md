---
id: system-prompt
status: verified
surfaces: [tui, cli]
depends: [crates/construct-core/src/prompt.rs, crates/construct-core/src/prompt, crates/construct-core/src/agent/system.rs, crates/construct-tui/src/prompt_view.rs, crates/construct-tui/src/overlays/prompt.rs, crates/construct-tui/src/app/prompt_cmd.rs, crates/construct/src/cli/prompt.rs]
verified_at: b592d2ef21
verified_deps: 5ece88b5a7d1cbca
---
# System prompt view

`/prompt` in the TUI and `construct prompt` in a shell show the system prompt a session sends, put together from everything it is made of: construct's rules, live values (environment, sandbox), the project's AGENTS.md or CLAUDE.md, what was learned, and the skill index. Each section has its own color, a size, and where its words come from. What this session does not have is listed with the reason. The words are exactly what the model reads: markdown marks stay visible, only color and wrapping are added.

## Sub-features

- `prompt-summary` the first rows give the total size, an estimate in tokens (4 characters each), a bar with each section's share, and a row per section: name, source, characters, percent.
- `prompt-sections` each section starts with a colored `▌ name` header and has a gutter in its color: rules blue, live values cyan, the project file green, learned orange, skills lavender. Headings are bold, `- cwd:`-style leads and backticked code are colored. A project file over the 8,000-byte cap gets a yellow `⚠ AGENTS.md is cut: the model sees N of M lines` row.
- `prompt-left-out` `Not in this prompt` lists the absent parts and why, such as `Peers rule — this home has no hub`.
- `prompt-keys` ↑↓ or j/k scroll, page up/down ten, home/end jump, tab and shift-tab go to the next and previous section, `y` copies the exact text, esc or `q` closes.
- `prompt-cli` `construct prompt` prints the same page for a new session in this directory, with no key, request or journal row; colors only on a terminal without `NO_COLOR`. `--raw` prints the exact text alone. `--tools` adds each tool definition sent beside the prompt with its arguments and size.
- `prompt-past` `construct prompt --session <id>` shows the prompt that session recorded, and `--diff` what changed between it and the one a session here gets now.

## How to get to it (user POV)

- Type `/prompt` once the session has started, or run `construct prompt` in the project directory.

## Done when

- `construct prompt --raw` is byte for byte the system message of the next session's first request, and `--tools` names exactly the tools that request offers.
- The overlay shows every section in its color, names a cut project file and the absent parts, and closes back to the transcript. No model request is made.

## Driving it

Preconditions:

- Baseline state. Recipe: `.agents/skills/verify-construct/recipes/system-prompt`; `setup.sh` writes an AGENTS.md over the cap.

- **Overlay.** Drive: `.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/system-prompt`. Expect: `/prompt` opens the box; `▌ Rules` is `#7aa2f7`, `- cwd:` `#7dcfff`, `# House rules` bold `#9ece6a`, the cut notice `#e0af68`; tab reaches each section; end shows `Not in this prompt`. Evidence includes `top.png`, `project.png` and `left-out.png`.
- **Second view.** Drive: the recipe's `check.sh` (run automatically). Expect: `ok: one request, and construct prompt --raw is byte for byte its system message`.
- **Command line.** Drive: `cargo test -p construct-dev --test it prompt_view::`. Expect: the raw text and tool names match the first request, a past session's prompt and diff are right, and `/prompt` sends nothing.

## Gotchas

- The overlay shows what this process sends. A resumed session gets a freshly built prompt, but the journal keeps the one from its first start, which is what `--session` shows.
- Tools of MCP servers are not in `--tools`: listing them would start the servers. The command names the servers it skipped.
- With `[context] strategy = "optchat"` the strategy adds its own guide after this text in each request; the view does not show it.
- `/prompt` while focused on a peer says to run `construct prompt` on that machine: the peer builds its own.
