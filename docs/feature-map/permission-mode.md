---
id: permission-mode
status: verified
surfaces: [tui, cli]
depends: [crates/construct-core/src/config/permissions.rs, crates/construct-core/src/permission/risk.rs, crates/construct-core/src/permission/rules.rs, crates/construct-core/src/permission/perms/command.rs, crates/construct-tui/src/app/commands.rs, crates/construct-tui/src/app/status.rs, crates/construct-tui/src/overlays/ask/draw.rs]
verified_at: 2b7f9011940b8bce61369baf626af7f74602bcfc
verified_deps: aeb54ad3d11ca4ea
---
# Permission modes and command gating

`/mode [default|auto|strict]` (and `--mode` / `--permissions` on the CLI, or `[permissions] mode` in `$CONSTRUCT_HOME/config.toml`) controls how aggressively construct gates outside-workspace paths and shell commands (#451). Non-default modes show a subtle status-line badge beside the model name (`auto` in cyan, `strict` in yellow). Unambiguously catastrophic shell commands (`rm -rf .git`, `git reset --hard`, `git push --force`, `curl | sh`, `curl -F/@`) always open a `PERMISSION` prompt (`Request::Command`) in every mode, or auto-deny in headless runs.

## Sub-features

- `mode-command` `/mode` prints the active mode and usage; `/mode auto` and `/mode strict` switch mid-session, journal a `permission_mode` row, and display the status-line badge.
- `auto-outside-reads` in `auto` mode, benign outside-workspace reads (excluding protected host roots, secret files, and broad roots like `/` or `~`) auto-allow and journal `access` with `decision = "auto_allow"` and `source = "auto_mode"`.
- `command-gating` catastrophic commands (all modes), gray-zone mutating/infra/obfuscated commands (`auto`/`strict`), ordinary non-Bucket-1 commands (`strict`), and explicit `[permissions] ask` rules prompt via `Request::Command` with once/session/deny choices.
- `rules-and-network` `[permissions]` `allow`/`ask`/`deny` rules govern paths (`read:`, `write:`, `path:`), shell (`shell:`, `bash:`), and operations (`op:`, `operation:`) with `deny > ask > allow` precedence without ever overriding protected roots or secret files; `[sandbox] network = "off"` wires `Policy.no_network` to shell calls.

## How to get to it (user POV)

- Type `/mode auto` (or `/mode strict` / `/mode default`) in the TUI, pass `--mode auto` on the CLI, or set `[permissions] mode = "auto"` in `$CONSTRUCT_HOME/config.toml`.

## Done when

- `/mode auto` shows the cyan `auto` badge on the status line, auto-allows a benign outside read without prompting, and opens the `PERMISSION` command prompt on `git reset --hard`, journaling `permission_mode`, `auto_allow`, and `deny` rows.

## Driving it

Preconditions:

- Baseline state; `setup.sh` writes `{outside}/readme.txt` containing `outside readme text`. Recipe: `.agents/skills/verify-construct/recipes/permission-mode`.

- **Switch mode and check badge.** Drive: `type /mode`, `wait "▸ /mode"`, `key enter`, `wait "permission mode: default"`, `type /mode auto`, `gone "▸"`, `key enter`, `wait "permission mode → auto"`, `expect-style "[auto]" fg=#7dcfff`, `image {evidence}/mode-auto-badge.png`. Expect: cyan `[auto]` badge on the status line beside the model name.
- **Auto-allow outside read and gate flagged command.** Drive: `type check the repo`, `key enter`, `wait "PERMISSION" 8000`, `sleep 600`, `expect "A shell command was flagged for review:"`, `expect "catastrophic: git reset --hard"`, `expect-style "Allow and run once" fg=#9ece6a bg=#2c3048 bold`, `image {evidence}/command-prompt.png`, `type n`, `wait "denied: command (catastrophic)"`, `wait "finished safely"`. Expect: outside read succeeds without prompting, flagged command opens `PERMISSION` prompt and is denied on `n`.
- **Second view.** Drive: `.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/permission-mode`. Expect: `ok: /mode auto badge shown, outside read auto-allowed, flagged command denied and journaled` — last request has `outside readme text` and `declined`; `journal.txt` records `permission_mode`, `auto_allow` (`source: "auto_mode"`), and `execute` `deny`.

Contract tests: `crates/construct-core/tests/permissions_policy.rs`, `crates/construct-dev/tests/permissions_mode.rs`.

## Gotchas

- Wait for the `/` palette (`wait "▸ /mode"` for bare `/mode`, `gone "▸"` after typing `/mode auto`) before pressing enter, and sleep 600 ms after `wait "PERMISSION"` so the prompt grace timer elapses.
