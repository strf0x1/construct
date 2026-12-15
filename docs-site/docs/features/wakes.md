---
title: Wakes
---

# Wakes

A wake starts an agent turn when something happens. For example, you can have construct read a failing build log while you work in another terminal.

## Watch a build fail

In the full build, add this trigger once to `$HOME/.construct/config.toml` (or your custom construct home). Use a test directory with no sensitive files. This example sends a model request when the log matches.

```toml
[[wakes]]
name = "build-demo"
kind = "log"
path = "build-demo.log"
match = "FAIL"
prompt = "Summarize the failing test and suggest one next check. Do not edit files."
```

In the first terminal, create the log before starting the watcher.

```sh
touch build-demo.log
construct watch
```

In a second terminal in the same directory, confirm that `build-demo` appears in the list. On first start, the watcher skips old lines. Give it a few seconds to find the end of the file before appending a failure.

```sh
construct wake list
sleep 3
printf '%s\n' 'FAIL checkout_test expected 200, got 503' >> build-demo.log
```

In the first terminal, look for `watch: wake "build-demo"` followed by a session ID. Run `construct sessions show ID` with that ID to see the turn about `checkout_test`. If nothing happens, check that you appended the line after the watcher started and that both terminals use the same construct home. Stop the watcher with Ctrl+C and remove the demo trigger when you’re done.

## When a wake arrives

A busy agent finishes its turn before receiving the next event. The journal records arrival as `WakeReceived` and delivery as `WakesDelivered`. Log lines and webhook bodies are always marked untrusted. Put your instructions in `prompt` so the model can tell them apart from incoming data.

## Sources

The kinds are `timer` (a fixed interval), `command` (a shell command under the sandbox, polled), `cli` (`construct wake emit <name>` over the local socket), `file` (a file, directory or glob that changes; polled every second by default), `log` (one log tailed through truncation and rotation) and `webhook` (a payload the hub relays to a peer). `file` and `log` need the `wakes` feature.

Paths resolve through the session's sandbox policy, so one the session could not read is refused with the `[sandbox] allow_read` fix. `debounce` folds a burst into one bounded event, and a log keeps its cursor in `$CONSTRUCT_HOME/wakes/cursors/`. `construct wake emit` sends an event to a running watcher over the private `wake.sock`; `construct wake list` shows whether a watcher is listening.

## `[[wakes]]` triggers

`[[wakes]]` is plural; the limits are the singular `[wake]`. No trigger ships configured.

| Key | Default | Meaning |
|---|---|---|
| `name`, `kind` | required | Unique name; what produces the wake |
| `every` | none | Interval, or poll interval for `file` and `log` |
| `command`, `path`, `paths`, `match` | none | What a `command` runs; what a `file` watches or a `log` tails, and its regex |
| `debounce`, `cooldown`, `coalesce`, `ttl` | none | Burst fold, quiet period, batch window, expiry across a restart |
| `session` | `"dedicated"` | `fresh`, `dedicated`, `dedicated:<lane>` or `shared` |
| `untrusted`, `learn` | by kind / `false` | Trust override; whether wake turns may spawn learning |

`prompt` adds an operator instruction to the payload, and `match_summary` only wakes the model when the summary contains a substring. A `timer` and a `command` require a non-zero `every`; a `log` requires `path` and `match`; a `file` requires at least one path; duplicate names fail config load. `learn` is off by default so routine headless checks do not churn the learner.

### Dedup, cooldown and TTL

An event carries an optional dedup key, and events with the same key count once inside a trigger's coalescing window. The trigger's `cooldown` then suppresses every batch until it passes. `ttl` bounds a queued event across a restart. The runtime defaults are `max_concurrent_turns = 2` (at least 1), `idle_evict = "5m"` and `default_ttl = "15m"`.

## The wake tool

A build with the `wake-tool` feature gives the model a `wake` tool in the `wakes` group. It offers only kinds that watch something local: `timer`, `command`, `file` and `log`. `cli` and `webhook` belong to an operator.

A session may have 8 wakes set at once. A wake fires 5 times by default and at most 50, lasts 30 minutes by default and at most 24 hours, and needs an `every` of at least 5 seconds.

An ephemeral wake is a background job of kind `wake`: each fire is its own turn with the fenced event, the job hands over to the next while fires and time remain, and it dies with the process. `construct run` waits for every running job, a wake's included. `persistent = true` asks a `wake.persist` operation question headed "Keeps a wake past this session", showing the exact `[[wakes]]` entry; only a yes appends it to `config.toml`, and a headless run with nobody to ask writes nothing.

## Wake scripts

A build with the `script` feature can run JavaScript filters over events before any model call, at zero tokens. A script in `$CONSTRUCT_HOME/scripts/wakes/` declares which triggers it handles:

```js
export const wake = { on: ["disk", "ci"] };   // trigger names, or "*"
export async function onEvent(event, ctx) {
  const n = (ctx.state.get("n") ?? 0) + 1;
  ctx.state.set("n", n);
  if (n >= 3) ctx.wake({ summary: `disk noisy ${n} times` });
}
```

An event reaches a session only if `onEvent` calls `ctx.wake`. `ctx.state` is a small per-script SQLite store committed only on a clean return, and `ctx.log` records lines. `ctx.wake` takes `{ summary, data, session, untrusted }`, may be called once per event, and can make an event untrusted but never trusted. A script that throws after `ctx.wake` wakes nothing and writes no state.

Before deciding, a script may look with read-only `ctx.tools`: `read`, `grep` and `glob` only, never the shell, in the watch process's working directory and sandbox. A call that would need permission is refused, never queued. Each event allows 4 calls and 5 seconds of tool time, held off the script's clock, and each call is journaled as a `child_tool` row under the wake. `construct watch` and `construct peer` attach these tools once the working directory is resolved.

Scripts hot-reload at an event boundary: a file is compared by content, and a new version replaces the live one only once it loads cleanly. A broken edit leaves the previous version running and is reported once, on the next passed event. A script that throws or exceeds its limits drops the event. Only `$CONSTRUCT_HOME/scripts/wakes/` is read, so project wake scripts under `.construct/scripts/` are never read.

## Lanes

`session` decides where a wake lands. `fresh` starts a new session each time; `dedicated`, the default, keeps one session per named trigger and rehydrates it across restarts by its journaled origin; `dedicated:<lane>` uses a named lane. `construct watch` caps concurrent wake turns and evicts idle wake agents after `idle_evict`; at a hub, a peer's own sessions become wake lanes.

## Config and verify

```toml
[[wakes]]
name = "health"
kind = "timer"
every = "30m"
session = "dedicated"
cooldown = "5m"

[[wakes]]
name = "ci"
kind = "log"
path = "ci.log"
match = "FAIL"
session = "dedicated:ci"
debounce = "2s"
ttl = "1h"
learn = false
```

```sh
construct wake list
```

That prints whether the watcher is running and one line per trigger with its kind, session policy and schedule. Start the watcher with `construct watch`, then fire a configured trigger with `construct wake emit health --summary "nightly check"`.
