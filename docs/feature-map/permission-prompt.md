---
id: permission-prompt
status: built
surfaces: [tui]
depends: [crates/construct-core/src/permission, crates/construct-tui/src/overlays/ask, crates/construct-tui/src/turn.rs, crates/construct-tui/src/app/activity.rs, crates/construct-dev/tests/permission.rs]
---
# Permission prompt

When the model's tool call needs a path outside the sandbox, the TUI stops and shows a bordered PERMISSION panel with the tool and the paths. The choices are pinned at the bottom as a footer, colored by consequence: allow once and allow for this session in green, always allow (saved to `config.toml`) in amber, deny in red. The selected choice is a filled bar showing its full label, moved with `left`/`right`; a legend row underneath names the keys, and letter keys pick directly. A long command or path scrolls (`up`/`down`, `pgup`/`pgdn`, `home`/`end`) under a `rows A-B/N` position indicator while the choices stay put (#515). When the path's folder could be allowed instead, a `scope` row offers `this path` or `its whole folder` (the chosen one cyan and filled), `tab` switches it, and the hint line adds `tab scope`; a grant for the folder covers its other files without asking again. The answer is shown as a notice and the tool call goes ahead or fails accordingly.

## Sub-features

- `permission-prompt-panel` the panel, badge, paths and colored choices appear for a blocked file tool.
- `permission-prompt-select` left/right move the filled selection bar; enter confirms it.
- `permission-prompt-scroll` a command or path taller than the panel scrolls (up/down, pgup/pgdn, home/end) under a `rows A-B/N` indicator, with the choices pinned; the scroll keys never answer.
- `permission-prompt-keys` `y` `s` `a` `n` answer directly.
- `permission-prompt-scope` tab switches between this path and its whole folder.
- `permission-prompt-always` always allow writes the path to `[sandbox] allow_read`/`allow_write` in `config.toml`.
- `permission-prompt-shell` a blocked shell command asks, and allowing re-runs the command.
- `permission-prompt-ssh` the first blocked `ssh` asks for the `~/.ssh` folder once; session approval covers later ssh calls, and the command can read its config and keys.
- `permission-prompt-after-stop` past the stop-after breaker (three blocked shell calls in a turn, #64), a command naming only paths the user approved earlier this session, even once, still asks ahead instead of being refused; a path never approved is still refused unrun (#553).
- `permission-prompt-once-only` a write where the user's shell finds its programs (inside, or holding, a `PATH` directory the sandbox can't write, widened to the prefix of a `bin`, such as `/opt/homebrew` or `~/.local`) offers only `once` and `deny`, with an amber `! once only: your shell runs programs from here outside the sandbox` line; a lasting grant there would be a way out of the sandbox (#554).
- `permission-prompt-grace` keys pressed in the first 450 ms after the panel appears are ignored.

## How to get to it (user POV)

- Ask construct to do something that reads or writes outside the working directory, e.g. "read /some/other/dir/a.txt"; the panel appears on its own.
- Inside the panel: `left`/`right` move the selection and `enter` confirms it; `up`/`down`, `pgup`/`pgdn`, `home`/`end` scroll long content; `y`, `s`, `a`, `n`; `tab` for scope; `esc` interrupts the turn.

## Done when

- The panel shows `PERMISSION`, the blocked path, and the choices in their consequence colors, with the selected choice's label a filled bar.
- Moving the selection moves the fill; confirming "Allow for this session" shows `allowed for this session` and the model's next request carries the file's contents as the tool result.
- A command taller than the panel scrolls under a `rows A-B/N` indicator with the choices pinned; the scroll keys never answer the prompt.
- The journal has one `access` row with the chosen decision.
- "Always allow" leaves the path in `config.toml`; "Deny" gives the model an error result.
- With the scope switched to `its whole folder`, a later read of a sibling file goes ahead without a second panel, and the one `access` row names the folder.

## Driving it

Preconditions:

- Baseline state; `setup.sh` writes `{outside}/a.txt` containing `alpha`. Model: read `{outside}/a.txt`, then say `all done`. Recipe: `.agents/skills/verify-construct/recipes/permission-prompt`.

- **Trigger.** Ask for the read. Drive: `type read it`, `key enter`, `wait "PERMISSION" 8000`, `sleep 600`. Expect: the panel with the path.
- **Look.** Check the colors. Drive: `snap --style prompt`, `expect-style "Allow once" fg=#9ece6a bg=#2c3048 bold`, `expect-style "session" fg=#9ece6a bg=default !bold`, `expect-style "always" fg=#e0af68 bg=default`, `expect-style "deny" fg=#f7768e bg=default`, `image {evidence}/prompt.png`. Expect: all checks pass; the PNG shows the panel.
- **Select.** Move right. Drive: `key right`, `sleep 100`, `expect-style "Allow for this session" fg=#9ece6a bg=#2c3048 bold`. Expect: the fill moved.
- **Confirm.** Drive: `key enter`, `wait "allowed for this session"`, `wait "all done"`. Expect: the panel is gone and the turn finishes.
- **Scroll.** A tall flagged command. Drive: `.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/permission-scroll` (`type reset it`, `key enter`, `wait "PERMISSION"`, `expect "rows 1-"`, `key down` ×3, `expect "rows 4-"`, `key pgdn`, `expect "rows 9-"`, `key end`, `key home`, `expect "rows 1-"`, then `type n`). Expect: the command scrolls under the indicator, `deny` and the choice bar stay on screen, and the answer is deny.
- **After the stop.** Drive: `.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/permission-breaker` (`type list the sibling`, `key enter`, `wait "PERMISSION"`, `type y`, `wait "allowed once"`, `wait "PERMISSION"`, `expect "Allow and run the command"`, `type y`, `wait "all done"`). Expect: the second panel appears after `3 shell calls this turn were blocked`; `check.sh` prints `ok: approved path asked and ran past the stop; new path refused; two once rows`.
- **Once only.** Drive: `.agents/skills/verify-construct/recipes/permission-once-only` (a fake `brew` under `{outside}/homebrew`, whose `bin` its `drive.env` puts on `PATH`; `type install pipx`, `key enter`, `wait "PERMISSION"`, `expect "once only: your shell runs programs"`, `expect "[y] once"`, `gone "[s] session"`, `gone "[a] always"`, `type s` does nothing, `type y`, `wait "all done"`). Expect: the legend is `[y] once   [n] deny`; `check.sh` prints `ok: once-only write offered; rerun installed; one once write row; nothing saved`.
- **Second view.** The recipe's `check.sh`. Drive: `.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/permission-prompt` (runs it after the drive). Expect: `ok: tool result carried the file; access row decision=session` — the last `requests/req-*.json` holds `alpha` in its tool message, and `journal.txt` has one `access` row with `"decision":"session"`.

## Gotchas

- Keys sent within 450 ms of the panel appearing are dropped on purpose; always `sleep 600` first.
- The border breathes between two ambers, so `settle` never returns while the panel is open.
- `expect-style` checks the first occurrence on screen; the path or your typed message can contain the same words.
- The recipe drives `panel`, `select` and `grace`; `permission-scroll` drives `scroll`; `permission-breaker` drives `after-stop`; `permission-once-only` drives `once-only`. The `keys`, `scope`, `always`, `shell` and `ssh` sub-features are proven by `cargo test -p construct-dev --test it permission::` (the same binary in a pty, asserting screen, results, journal and `config.toml`); to see them, copy the recipe and change the keys.
- `expect-style "session"` matches the legend word, not the detail bar: before moving, "session" only occurs in the legend; the detail bar holds the selected choice's label.
