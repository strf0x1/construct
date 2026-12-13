# 0087 — A machine without a sandbox falls back by `[sandbox] fallback`

Status: accepted, 2026-12-12. Amends 0004 (Landlock via re-exec), whose
"if Landlock is unavailable the command fails" it replaces with a setting.

## Context

The first Raspberry Pi run showed that the stock Raspberry Pi OS kernel
(`6.18.65+rpt-rpi-v8`) is built without Landlock: `# CONFIG_SECURITY_LANDLOCK
is not set`, boot initializes `lsm=capability` only, and
`landlock_create_ruleset(NULL, 0, VERSION)` fails with `ENOSYS`. No `lsm=`
boot argument can turn it on.

ADR 0004 made that case fail closed: every shell call failed with `exit 126`
and a message naming `[sandbox] mode = "off"`. In practice that was worse than
either choice it stood for:

- The model can't fix it, but it can retry. A free model spent four `bash`
  calls and 394 seconds on the same error.
- A path prompt ("read access to /tmp") still appeared for a command that
  could never run.
- The fix was in a tool result, cut off by the TUI, and addressed to the model.
- `mode = "off"` written into a stamped peer binary turns the sandbox off on
  every machine it is dropped on, including those that have Landlock.

The options were to keep failing closed with a clearer message, to run
unconfined silently, or to make the choice explicit and ask by default.

## Decision

- `config::sandbox_missing()` asks the kernel once per process whether it can
  sandbox commands (Landlock ABI ≥ 1 on Linux; always on macOS, ADR 0028;
  never elsewhere). The result is held in a `OnceLock` and never written down.
  `CONSTRUCT_SANDBOX_PROBE=missing` makes a process behave as if the machine
  had none; it is how tests reach the fallback, and it can't disable a sandbox
  by itself.
- `[sandbox] fallback` applies only when the machine has no sandbox and
  `mode` isn't already `"off"` (`SandboxConfig::fallback_for`):
  - `ask` (default): the first shell call puts one `sandbox.off` operation
    question to the user. "Once" runs that command without a sandbox, and
    "this session" runs every later one too. A "no", or nobody to ask (`run`,
    `watch`, a detached `peer`), is remembered for the session, so the question is asked once and the model is told not to call
    bash again. Jev never answers it (`operation.rs`).
  - `off`: `Policy::new` sets `off`, exactly as `mode = "off"` does, for every
    spawn site: shell, background jobs, MCP servers, `command` wake probes.
  - `refuse`: shell calls fail before anything spawns, telling the model to
    use the file tools. The file tools keep their in-process path checks.
- The fallback is never silent. The system prompt's `# Sandbox` block states
  it. The manifest records it as `sandbox_fallback`, in the journal and in
  `construct manifest`. The TUI shows a `sandbox` row on the splash and a
  `[no sandbox]` (yellow) or `[sandbox off]` (red) badge on the status line
  for the whole session. `run`, `watch`, `peer` and `acp` print a
  `construct: warning:` line on stderr.
- The helper's own error, still reachable by MCP servers and wake probes under
  `ask` or `refuse`, now names `[sandbox] fallback = "off"`.

## Consequences

- A Pi, or any kernel without Landlock, works out of the box in the TUI after
  one question. An unattended drop needs `fallback = "off"` (baked in with a
  `construct build --settings` file), which still sandboxes the machines that can.
- Under `ask`, only shell calls ask. MCP servers and `command` wake probes
  started before a "yes" fail with the helper's message; the answer is
  `fallback = "off"`.
- "This session" makes shell calls unconfined but leaves the file tools'
  path checks on, so a file tool can still ask about a path that `cat` could
  read. This is the same split as a session grant today, in the other direction.
- A platform with no backend at all (neither Linux nor macOS) used to run
  shell commands unconfined without a word. It now takes the fallback too.
- Revisit when a second Linux backend lands: an unprivileged user and mount
  namespace works on the same Pi (`unshare --user --map-root-user --mount
  true` succeeds), so `missing()` would report no sandbox only where neither
  Landlock nor namespaces work.

## Evidence

- On the Pi: `syscall(444, NULL, 0, 1)` → `-1 38` (ENOSYS),
  `/boot/config-6.18.65+rpt-rpi-v8` has `# CONFIG_SECURITY_LANDLOCK is not
  set`, dmesg shows `LSM: initializing lsm=capability`.
- `crates/construct-dev/tests/sandbox_fallback.rs`: `off` runs a command that
  reads construct's own config, `refuse` spawns nothing, `ask` with nobody to
  answer asks once and denies twice, and a machine with a sandbox ignores the
  setting.
- Recipe `sandbox-fallback`: splash row and badge, one `sandbox.off`
  question answered for the session, two commands run.
