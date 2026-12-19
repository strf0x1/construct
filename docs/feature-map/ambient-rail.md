---
id: ambient-rail
status: verified
surfaces: [tui]
depends: [crates/construct-tui/src/overlays/rail, crates/construct-tui/src/overlays/peers/tile.rs, crates/construct-tui/src/app/view.rs, crates/construct-tui/src/app/events.rs, crates/construct-core/src/mcp/mod.rs, crates/construct-core/src/wake/status.rs, crates/construct-tools-wake/src/live/mod.rs, crates/construct-script/src/wake/mod.rs]
verified_at: 772b400e052968de2ad349f5a3cc46e9fd7bf0e9
verified_deps: bfe8c2fc8893cb2a
---
# Ambient right-side rail

On wide terminals (120 columns and up) the TUI reserves a transparent right margin and stacks quiet, auto-hiding sections: peers, configured MCP servers, and active wakes / wake scripts. Each section renders only when non-empty; there is no solid sidebar background, so transcript prose stays in its own measure and never collides with the rail. Below 110 columns the rail collapses (hysteresis between 110 and 119), and `/rail [on|off]` toggles it by hand. The first frame never waits for the rail: MCP statuses come from a non-blocking snapshot in `Catalog`, ephemeral wakes from a read-only snapshot on the `wake` tool, and a running `construct watch`'s persistent wakes/scripts are polled from `wake.sock` off the UI thread after the first frame.

## Sub-features

- `rail-peers` the peers section reuses the compact peer rows (state, code, `?N`, `!N`, model and `(hub)`), rendered without a background fill.
- `rail-mcp` configured servers show `○ name` (idle), `● name Nt` (connected with tool count), `◌ name` (starting) or `✗ name error`; enabling one through `enable_tools` updates the rail and the status-line group labels immediately.
- `rail-wakes` ephemeral wakes and a running watcher's persistent wakes/wake scripts show `↻ label ×N · countdown` (or `⏸ label paused`), with the watcher's counts from a `status` query over `wake.sock`; a wake script that failed to load shows `✗ label error` in red.
- `rail-collapse` the rail hides below 110 columns without occluding transcript text and `/rail` / `/rail on` / `/rail off` toggles it on wide terminals.

## How to get to it (user POV)

- Run `construct` in a terminal at least 120 columns wide; `/rail off` gives the full-width transcript and `/rail on` restores the rail.

## Done when

- A configured MCP server shows idle, then connected with its tool count after `enable_tools`, the status bar adds `mcp:<name>`, and a running watcher's timer wake and script run counts appear with a countdown; a broken wake script shows `✗ broken error`.
- `/rail off` and resizing below 110 columns remove the rail and leave the transcript readable.

## Driving it

Preconditions:

- `setup.sh` writes a `config.toml` with an idle MCP server, a 5-minute timer wake and a CLI wake, adds a working `gate.js` wake script and a broken `broken.js`, starts `construct watch`, and emits one event so `gate`'s run count is 1. Recipe: `.agents/skills/verify-construct/recipes/ambient-rail`.

- **Wide and update.** Drive: `wait "○ calc"`, `wait "lint-watch ×0"`, `wait "gate ×1"`, `wait "✗ broken error"`, `expect-style "✗" fg=#f7768e`, `type use calc`, `key enter`, `wait "● calc 2t"`, `wait "mcp:calc"`, `wait "w1 timer every 1h"`, `expect-style "●" fg=#9ece6a`, `image {evidence}/wide.png`. Expect: idle MCP row `○ calc`, connected `● calc 2t`, the status bar's `mcp:calc`, the ephemeral wake with its countdown, and the broken script's red error row.
- **Toggle and collapse.** Drive: `type /rail off`, `key enter`, `gone "lint-watch"`, `type /rail on`, `key enter`, `resize 100 30`, `gone "lint-watch"`, `wait "both are on"`. Expect: `/rail` hides and restores it at wide width, and the narrow terminal collapses it with the transcript still readable.
- **Second view.** The recipe's `check.sh`. Drive: `.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/ambient-rail`. Expect: `ok: rail showed MCP idle→2t, watch/script counts and a broken script's error, toggled off, collapsed narrow; enable_tools reached the model` — the next request carried `mcp__calc__add`, the journal's `enable_tools` `tool_end` data carried `mcp:calc`, and `watch.log` shows the script run and the broken script's load error.

## Gotchas

- The rail reserves its margin only above 120 columns; terminal resizes between 110 and 119 keep the previous state until one side is crossed.
- `wake.sock` is only served while `construct watch` (or `construct peer` with wakes) runs; without it only ephemeral wakes appear in the wakes section.
- The first frame is drawn before the session catalog exists, so MCP rows appear once the agent is ready; the watcher's script count arrives on the poller's first tick.
