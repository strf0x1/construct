---
id: codemode-children
status: verified
surfaces: [tui]
depends: [crates/construct-tui/src/transcript, crates/construct-tui/src/app/events.rs, crates/construct-script/src/tool/host.rs, crates/construct-script/src/tool/code.rs, crates/construct-core/src/event.rs, crates/construct-core/src/event/projection.rs]
verified_at: 1f06ee04b7a87d05e614ae7087fd614439a1e4de
verified_deps: ad7984f3f65b2899
---
# A program's calls under its row

With code mode on (`[tools.codemode] mode = "on"` or `"only"`), the calls a `codemode` program makes are listed under its row as they run, and so are a tool script's `ctx.tools` calls. Each child line shows `├`/`└`, a spinner while it runs and then ✓ or ✗, the tool's name, the argument its display hints name (the path for `read`, the command for `bash`), and its time. The program's own line shows its code. Collapsed, a finished row lists the latest six children under `┆ N earlier calls (ctrl+o)`; ctrl+o lists them all. The program's answer is previewed below its children. A resumed session lists the children it journaled (ADR 0080).

## Sub-features

- `children-live` a child appears when it starts (live `child_tool_start`) and settles to ✓ or ✗ on its journaled `child_tool`; calls run at the same time spin together.
- `children-collapse` past six children, a settled row shows the latest six under a count of the earlier ones; ctrl+o shows every child.
- `children-resume` reopening a session lists each call's children from the journal; a child still running when its turn ends is marked ✗.

## How to get to it (user POV)

- Turn code mode on in `config.toml`, ask for something the model does with one `codemode` program, and watch its row while it runs; press ctrl+o once it has finished.

## Done when

- While the program's slow command runs, its row shows `├ ✓ read a.txt`, `├ ✗ read missing.txt` and `└` with a spinner beside `bash sleep 1.5; echo slow-done`.
- Settled, the row shows `┆ 2 earlier calls (ctrl+o)` and ends with `└ ✓ read g.txt`, without `read a.txt`.
- After ctrl+o, every child is listed, `read a.txt` and `read missing.txt` included, and there is no count line.
- The journal has eight `child_tool` rows under the `codemode` call, the `bash` one carrying `slow-done` and the missing read `"ok":false`.

## Driving it

Preconditions:

- Code mode on. Recipe: `.agents/skills/verify-construct/recipes/codemode-children`; its `setup.sh` writes a config with `[tools.codemode] mode = "on"` and the files `a`, `c` to `g` `.txt`. The scripted model calls `codemode` once with a program that reads `a.txt` and `missing.txt` and runs `sleep 1.5; echo slow-done` in one `Promise.allSettled`, then reads five more files, then replies.

- **Running.** Drive: `type run the program`, `key enter`, `wait "sleep 1.5"`, `snap --style running`. Expect: two settled reads (✓ and ✗) and the spinning `bash` as the last child.
- **Settled.** Drive: `wait "summarised the eight calls"`, `wait "ask construct anything… (/help)"`, `snap settled`. Expect: `┆ 2 earlier calls (ctrl+o)` and six children ending in `└ ✓ read g.txt`.
- **Expanded.** Drive: `key ctrl-o`, `snap expanded`. Expect: all eight children, no count line.
- **Second view.** The recipe's `check.sh` reads the journal: eight `child_tool` rows under the `codemode` call's id, `slow-done` in the `bash` row, the missing read failed. Drive: `.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/codemode-children`. Expect: `ok: 8 child calls journaled under codemode; listed under its row while running (✓, ✗, spinner), collapsed to 6 with a count when settled, all 8 with ctrl+o`.

## Gotchas

- A child appears when it actually starts, after it has its turn: a call that changes things waits for those asked before it, so it is not listed until they end.
- `child_tool_start` is live only (`Event::durable() == false`): a resumed session has just the `child_tool` rows, so its children appear already settled. `crates/construct-tui/src/transcript/child.rs` unit-tests both paths.
- ACP clients see only the `codemode` call: nesting children over ACP is a `sprawlcommons-acp` change first.
