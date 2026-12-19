---
id: agent-wakes
status: verified
surfaces: [tui, cli]
depends: [crates/construct-tools-wake/src, crates/construct-core/src/permission/persist.rs, crates/construct-tui/src/overlays/ask/draw.rs, crates/construct-dev/tests/wake_tool.rs]
verified_at: 772b400e052968de2ad349f5a3cc46e9fd7bf0e9
verified_deps: 1b58544eee7c330c
---
# Agent wakes

The model can set its own wakes with the `wake` tool (in the `wakes` group): a timer, a sandboxed command, a file change or a log line that starts a turn when it fires. A wake it sets lasts this session only, fires a limited number of times and dies with the process. Asking for a persistent one puts the exact `[[wakes]]` entry in front of the user; only their yes writes it to `config.toml`, for `construct watch` and `construct peer` (ADR 0079, #421).

## Sub-features

- `agent-wakes-ephemeral` `create` sets a wake as a background job of kind `wake`; each fire is a turn of its own with the fenced event, and the job hands over to the next while fires and time are left.
- `agent-wakes-manage` `list`, `pause`, `resume`, `remove`; a removed or paused wake's job is cancelled and wakes nobody.
- `agent-wakes-persist` `persistent = true` asks a `wake.persist` operation question headed "Keeps a wake past this session"; a yes appends the entry, a no or a headless run writes nothing. A running `construct watch` reloads and activates the new trigger without a restart; other processes read it at their next start.

## How to get to it (user POV)

- Ask construct to tell you when something happens, e.g. "tell me when app.log shows a 500 in the next hour". It turns on the `wakes` group and sets a wake; the reply comes by itself when it fires.
- Ask it to keep watching for good, e.g. "check CI every night": it asks you to approve a `[[wakes]]` entry.

## Done when

- A file wake set with `fires = 1` comes back as a second turn whose request holds `<job … kind="wake" status="completed">` with a `<wake … kind="file" untrusted="true">` block, and no further job starts.
- A wake with fires left reports `still set as job jN`; `remove` ends that job as `cancelled` with no delivery.
- After Ctrl-C and `--resume`, changing the watched file starts no job.
- Approving a persistent wake appends `[[wakes]] name = "nightly" …` after the existing config and journals an `operation` row with decision `once`; headless, it is `deny` and the file is unchanged.
- When a persistent wake is approved inside a running `construct watch` (with `op:wake.persist` allowed), its trigger is live immediately: emitting it or changing its watched path starts a turn with no restart.

## Driving it

Preconditions:

- `[tools] initial = ["wakes"]`. Model: a persistent `create` (`nightly`, timer every 24h, note `check CI`), then `persistent wake added`. Recipe: `.agents/skills/verify-construct/recipes/wake-persist`.

- **Ask.** Drive: `type check CI every night`, `key enter`, `wait "PERMISSION"`. Expect: the panel says `Keeps a wake past this session`, not `Uses host authentication`, and shows `wake.persist (nightly)` with the `[[wakes]]` entry.
- **Approve.** Drive: `type y`, `wait "persistent wake added"`. Expect: the panel is gone and the reply is drawn.
- **Second view.** The recipe's `check.sh`. Drive: `.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/wake-persist` (runs it after the drive). Expect: `ok: approved persistent wake written to config.toml; operation journaled as once`.

## Gotchas

- Firing, hand-over, remove and the restart are proven by `cargo test -p construct-dev --test it wake_tool::`, not by a recipe: a fire's turn is a background job like any other, already driven by `background-jobs`.
- `construct run` waits for every running job, a wake's included: a run with a long wake set ends when the wake does, is removed, or Ctrl-C.
- A log wake's cursor file is named after the wake's unique trigger name (`tool-<pid>-<ms>-<id>`), so each new wake starts at the log's end; the small file stays behind in `$CONSTRUCT_HOME/wakes/cursors/`.
