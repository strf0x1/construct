---
id: sandbox-fallback
status: verified
surfaces: [tui, cli]
depends: [crates/construct-core/src/config/sandbox/probe.rs, crates/construct-core/src/permission/perms/unsandboxed.rs, crates/construct-core/src/tools/builtin/shell/gate.rs, crates/construct-tui/src/app/splash, crates/construct-tui/src/app/status.rs]
verified_at: fd731eeeebdef57cf3b7d1cc1d6f7fe4abb3c47f
verified_deps: ea96361e5f985c6e
---
# Sandbox fallback

On a machine that can't sandbox shell commands (a kernel without Landlock, such as Raspberry Pi OS's), `[sandbox] fallback` decides what happens, and construct says so (ADR 0087). With the default, `ask`, the splash shows a yellow `sandbox  none here: asks before the first command` row and the status line a yellow `[no sandbox]` badge. The first `bash` call opens a PERMISSION panel headed "This computer can't sandbox shell commands. Run them without one?" (`sandbox.off (shell commands)`). Allowing it once runs that command without a sandbox, and allowing it for the session runs every later one too. A "no" holds for the session, and the model is told not to call bash again. `off` runs every command without a sandbox and shows a red `[sandbox off]` badge; `refuse` never runs one. Headless commands print `construct: warning: …` on stderr.

## Sub-features

- `fallback-warning` the splash row and status-line badge before anything runs.
- `fallback-ask` one `sandbox.off` question; "this session" covers later calls.

## How to get to it (user POV)

- Run construct on a kernel without Landlock, or set `CONSTRUCT_SANDBOX_PROBE=missing` to make any machine behave like one.
- Set `[sandbox] fallback = "ask" | "off" | "refuse"` in `$CONSTRUCT_HOME/config.toml`.

## Done when

- Before the first turn, the splash and status line say the machine has no sandbox; the first `bash` call asks once, and "this session" lets a second call run without asking.

## Driving it

Preconditions:

- `CONSTRUCT_SANDBOX_PROBE=missing` (the recipe's `drive.env`), default config. Model: two `bash` calls that each write a file, then `both commands ran`. Recipe: `.agents/skills/verify-construct/recipes/sandbox-fallback`.

- **Warning.** Drive: `wait "ask construct"`, `expect-style "none here: asks before the first command" fg=#e0af68`, `expect-style "[no sandbox]" fg=#e0af68`, `image {evidence}/splash.png`. Expect: the yellow splash row and badge.
- **Ask.** Drive: `type make two files`, `key enter`, `wait "PERMISSION"`, `expect "This computer can't sandbox shell commands. Run them without one?"`, `image {evidence}/ask.png`. Expect: the `sandbox.off (shell commands)` question with once / this session / deny.
- **Session.** Drive: `type s`, `wait "both commands ran"`, `gone "PERMISSION"`. Expect: no second question.
- **Second view.** The recipe's `check.sh`. Drive: `.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/sandbox-fallback`. Expect: `ok: splash and badge warn, one sandbox.off question answered for the session …` — both files exist with their contents, the journal has a `sandbox.off` operation row with decision `session`, both `bash` calls ended ok, the manifest has `sandbox_fallback: ask`, and the first request's system prompt says the first bash call asks.

## Gotchas

- The journal has two `sandbox.off` rows: the answer, then the session grant matched on the second call.
- `off` and `refuse`, and `ask` with nobody to answer, are pinned by `crates/construct-dev/tests/sandbox_fallback.rs`, not this recipe.
- MCP servers and `command` wake probes don't ask under `ask`; they fail with the helper's message until `fallback = "off"`.
