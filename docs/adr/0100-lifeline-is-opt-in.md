# 0100 — A lifeline is opt-in: spawned hub/peer die with their spawner only when given a pipe

Status: accepted. 2026-12-20. Part of #449. Builds on ADR 0069, 0076, 0077.

## Context

A `construct hub` or `construct peer` spawned by another process had no
lifetime bound to its owner. When the owner died without cleanup — a
`SIGKILL`, a cancelled CI job, a harness timeout — the child was reparented
to PID 1 and kept running; a peer redials forever by design (ADR 0076), so
an orphan against a dead hub never exited. The observed leak was test and
verify-recipe processes, not production: nothing in the shipped binary
spawns a hub or a peer, and peers live across the network on other
machines.

## Decision

- **A pipe, not a signal.** The spawner creates an anonymous pipe and passes
  the read end to the child as fd 3 with `CONSTRUCT_LIFELINE_FD=3`
  (`construct_core::lifeline::attach`), keeping the write end. The child
  watches for EOF and shuts down gracefully, like a signal. The kernel
  closes fds on any process exit, including `SIGKILL`, so EOF is a reliable
  parent-death signal with no polling and no PID bookkeeping. The write end
  is `CLOEXEC`, so grandchildren the spawner forks cannot inherit it and
  keep the child alive. `PR_SET_PDEATHSIG` (Linux-only, racy, thread-scoped),
  `kqueue NOTE_EXIT` (macOS-only) and `getppid() == 1` polling (PID reuse)
  were rejected.
- **Opt-in, not default-owned.** A child with no `CONSTRUCT_LIFELINE_FD`
  never watches and behaves exactly as before. A manually started peer and
  an installed daemon (systemd/launchd, ADR 0076, 0077) never get a
  lifeline, so stay-up and infinite redial are unchanged. There is no
  bounded redial for "owned" peers: the lifeline already distinguishes
  "owner dead" from "hub temporarily down", and a redial cap would kill a
  peer during a long hub outage.
- **Who spawns with a lifeline.** Only test and recipe harnesses:
  `construct-dev`'s `Spawned` wrapper for e2e tests, and
  `construct-dev lifeline -- <cmd>` for verify recipes, whose teardown
  kills the supervisor and the child sees EOF. If a future in-product
  spawner appears, owned-vs-detached is decided per spawn, not globally.

## Consequences

- A `SIGKILL`ed test or recipe owner leaves no orphan hub or peer; the
  hub's `flock` and socket are released by the graceful shutdown.
- The hub and peer gain one `select!` arm each, active only when a
  lifeline fd is present.
- Windows is out of scope: the pipe works there, but the strong primitive
  is a Job Object with `KILL_ON_JOB_CLOSE`.
