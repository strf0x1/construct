---
id: config-edit
status: verified
surfaces: [tui, cli]
depends: [crates/construct-core/src/config_edit, crates/construct-core/src/config/class.rs, crates/construct-core/src/config/baked.rs, crates/construct-core/src/config.rs, crates/construct-core/src/permission/config.rs, crates/construct-core/src/permission/perms/unsandboxed.rs, crates/construct-core/src/permission/rules.rs, crates/construct-core/src/agent/mcp.rs, crates/construct-core/src/tools/ctx/config.rs, crates/construct-core/src/tools/builtin/config_file.rs, crates/construct-tui/src/overlays/ask/diff.rs, crates/construct-tui/src/overlays/ask/draw.rs, crates/construct-tui/src/app/events.rs, crates/construct-dev/tests/config_edit.rs]
verified_at: 0be65ff10a27a654c51d294bee024809e91e9736
verified_deps: 0f2c44ca668349e9
---
# Editing construct's settings

The agent changes `$CONSTRUCT_HOME/config.toml` or its project's `$CONSTRUCT_HOME/projects/<id>/config.toml` with the ordinary `read` and `edit` (or `write`) tools; construct brokers the edit instead of writing it (#555, ADR 0098; #580, ADR 0102 §3; #581, ADR 0102 §4; #583, ADR 0102 §5). It loads the proposed file with the startup loader (baked < stamped < global < project < env), compares it with the file key by key, and decides per setting: inert ones (model, compaction, TUI preferences, `[tools.web] search`, …) apply with one short notice line; ones that widen access (an `[mcp.<name>]` entry, `[sandbox] allow_read`/`allow_write`/`allow_env` additions, `[permissions]` allow rules, a url that a secret would newly go to) ask the user once in a PERMISSION panel showing the TOML diff, a construct-written effect line under each grant unit (`tools may write /private/tmp`), resolved paths with the written spelling when it differs, and any higher layer that will hide the change; a loosening of the sandbox or a refusal (`[sandbox] mode`/`fallback`/`network`, removing a `[sandbox] deny_read` or `[permissions] ask`/`deny` rule, `[permissions] mode`) is asked on its own with once/deny only and a red effect line; locked ones (hub and peer wiring, webhook listeners, `llm`, `github_gateway`, Deck's runtime keys, and any path reaching a protected place such as `~/.aws`, `~/.ssh` or construct's home) are refused with the reason. The model reads the file with `[mcp.*].env` values hidden and the tool result tells it what became of each key.

## Sub-features

- `config-edit-inert` an inert edit applies, keeps the user's comments, and shows `config: <key> → <value> (next session)` under the tool row.
- `config-edit-grant` a widening edit opens one PERMISSION panel titled `config.edit (<path>)` with the diff (removed lines red, added green), a blue `= <effect>` line under each grant unit from construct's class table and the key's doc (never the model's words), resolved paths showing both spellings when they differ (`~`, symlinks, relative paths), and `[y] once   [s] session   [n] deny`; `session` is offered only when every grant unit can take effect live (sandbox places, `[mcp.<name>]`, `[permissions] allow`), and writes nothing.
- `config-edit-secret` a change that sends a secret somewhere new adds an amber `! sends <SECRET> to <url>` line, and the secret's name is bold and underlined wherever it appears in the panel.
- `config-edit-override` when the environment (or, on a global edit, the project file) sets a key the edit changes, the panel adds an amber `! <var> sets <key>; this change won't take effect while it is set` line; a project list union does not hide a global list edit.
- `config-edit-project` an edit to `$CONSTRUCT_HOME/projects/<id>/config.toml` is brokered the same way, its PERMISSION panel title names that project path, and it applies only in that project; a repository's `.construct/config.toml` is never loaded.
- `config-edit-mcp` an approved `[mcp.<name>]` entry starts at the next turn's reload without a second question; a `session` answer starts it the same way without writing the file.
- `config-edit-loosen` a loosening edit is asked alone — never batched with another change — with `[y] once   [n] deny` only and one red `✗ <effect>` line in construct's words (`tools run with your own permissions: every file you can reach, the network, and construct's own keys` for `mode = "off"`); batched with an inert change, the inert one applies and the loosening is asked separately; headless refuses it.
- `config-edit-locked` a locked change is refused without a panel, the reason in the tool result.
- `config-edit-headless` `construct run` applies inert changes and refuses widening ones (nobody to ask).
- `config-edit-view` `read` and the content search see the file with `[mcp.*].env` values as `<hidden>` and other secrets redacted; a hidden value left alone is written back as it was.

## How to get to it (user POV)

- Ask construct to change a setting ("switch the model to x", "add the cua-driver MCP server", "let tools write /tmp"); it reads and edits `config.toml` itself. A widening change asks with the panel; `y` writes it, `s` applies it for this session without writing when offered, `n` leaves the file as it was.

## Done when

- After an inert edit the file has the new value with its comments, the transcript shows `config: model → "second-model" (next session)`, and the model's next request carries `- model: applied (next session)`.
- A widening edit shows the panel with the diff, the `= <effect>` line under the diff, resolved paths (both spellings when they differ), and any higher-layer warning; `[y] once   [s] session   [n] deny` for live units and only `[y] once   [n] deny` otherwise; a secret it would send is bold. Approving writes the file and the tool result says `approved`; a `session` answer writes nothing, says `approved for this session (not written)`, and leaves the place reachable for the rest of the session; denying writes nothing and says `denied by user`.
- The journal has one `operation` row per changed key: `"operation":"config.edit"`, `"scope":"<key>"`, `"decision"` one of `applied`, `approved`, `denied`, `refused`; a session answer is `approved` with reason `session only; config.toml not written`.
- A loosening edit (`mode = "off"`, removing a deny/ask rule, `[permissions] mode`) opens its own panel with only `[y] once   [n] deny`, the red effect line, and no mention of an inert change batched in the same edit; approving writes it, denying leaves the inert change applied.

## Driving it

Preconditions:

- `setup.sh` writes a `config.toml` with a comment, `model = "first-model"` and a `[providers.work]` entry whose key is `WORK_KEY`, and symlinks `{work}/link` to `{outside}`. Model: edit `first-model` to `second-model`, say `model set`, edit the provider's url to `https://elsewhere.example/v1`, say `provider moved`, add `[sandbox] allow_write = ["{work}/link"]`, say `path granted for the session`, write `{outside}/session.txt`, say `wrote through the session grant`. Recipe: `.agents/skills/verify-construct/recipes/config-edit`.

- **Inert.** Drive: `type switch the model`, `key enter`, `wait "model set"`, `expect "config: model → \"second-model\" (next session)"`, `expect-style "config: model" fg=#7aa2f7`, `image {evidence}/notice.png`. Expect: one accent notice line under the edit's row.
- **Grant.** Drive: `type move the provider`, `key enter`, `wait "PERMISSION"`, `sleep 600`, `expect "sends WORK_KEY to https://elsewhere.example/v1"`, `expect-style "WORK_KEY" fg=#e0af68 bold underline`, `expect-style "- base_url" fg=#f7768e`, `expect-style "+ base_url" fg=#9ece6a`, `expect "providers.work: Named endpoints"`, `expect "Write these settings to config.toml"`, `gone "[s] session"`, `image {evidence}/prompt.png`. Expect: the panel with the diff, the effect line, the bold secret name, once and deny only.
- **Approve.** Drive: `type y`, `wait "provider moved"`, `gone "PERMISSION"`. Expect: the edit's row says `providers.work: approved (next session)`.
- **Session.** Drive: `type let tools write there`, `key enter`, `wait "PERMISSION"`, `wait "tools may write"`, `expect "{outside}"`, `expect "written"`, `wait "[s] session"`, `sleep 600`, `key right`, `expect "Apply these settings for this session"`, `image {evidence}/session-prompt.png`, `type s`, `wait "path granted for the session"`, `gone "PERMISSION"`. Expect: the panel shows the resolved `{outside}` path and `(written {work}/link)`, offers the session answer, and writes nothing.
- **Loosen.** Drive: `type turn the sandbox off`, `key enter`, `wait "PERMISSION"`, `sleep 600`, `expect "tools run with your own permissions"`, `expect-style "tools run with your own permissions" fg=#f7768e`, `gone "[s] session"`, `image {evidence}/sandbox-off.png`, `type y`, `wait "sandbox disabled"`, `gone "PERMISSION"`. Expect: its own panel with the diff, one red effect line, once and deny only.
- **Second view.** The recipe's `check.sh`. Drive: `.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/config-edit`. Expect: `ok: inert model applied, provider approved with WORK_KEY named, session allow_write stayed live without writing, sandbox.mode off asked alone in red; comments kept; four config.edit rows`.

## Gotchas

- Keys sent within 450 ms of the panel appearing are dropped; `sleep 600` first.
- `expect-style "WORK_KEY"` matches the first occurrence: the `! sends` line, which sits above the diff.
- The recipe drives `inert`, `grant`, `secret`, `effect`, resolved paths, `session` and a solo `mode = "off"` loosening; `cargo test -p construct-dev --test it config_edit::` proves the env-override warning (including the project-layer warning and union exemption), `session` for sandbox places, MCP entries and permission allows, `mcp` (no second question, the server's tool answers), a solo loosening batched with an inert change, `locked` (`~/.ssh` and `~/.aws` refused without asking), `headless` and `view`, project-file edits applying only in that project with the project path in the panel title, a repository `.construct/config.toml` ignored, asserting the file, the tool results and the journal rows.
- On macOS run the recipe with `TMPDIR` set to a resolved folder without a trailing `/` (such as `/private/tmp/cv`): the panel shows resolved paths, and the default `$TMPDIR` is a symlinked one.
