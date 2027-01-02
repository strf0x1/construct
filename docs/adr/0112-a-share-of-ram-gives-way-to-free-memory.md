# 0112 — A share of RAM gives way to the memory that is free

Status: accepted. 2027-01-02. Extends 0061.

## Context

0061 caps a tool's process tree at half of RAM, and listed what that misses:
when other programs already hold most of the memory, a tool under its ceiling
can still bring the machine down.

It happened on 2027-01-02. On a machine with 125 GiB, where a model server and
everything else held about 72 GiB, a buggy `sort` written by a model grew to
48 GiB. That was under its 62.8 GiB ceiling, so the helper let it run. The
kernel ran out of memory and killed the model server, not the `sort`.

## Decision

When `[sandbox] memory_max` is a share (`"50%"`, the default), the helper
takes the lower of that share and 75% of the memory free when the call starts,
and never goes below 1 GiB. Free memory is `MemAvailable` on Linux and
`kern.memorystatus_level` on macOS; if it can't be read, the share stands.

A size (`"8G"`) is taken as written: the user chose it.

The message for a killed command says when its limit was lowered, and why.

## Consequences

- In the case above the `sort` would have been stopped near 40 GiB, with about
  13 GiB still free.
- Heavy work on a busy machine can be stopped sooner than before. The way out
  is a size, or closing something.
- The ceiling is set once, at the start. Several calls at once can still add
  up to more than is free, a program that grows later is not accounted for,
  and an MCP server keeps the ceiling it started with. Lowering it while a
  tree runs would kill an innocent one because of its neighbours.
- `construct manifest` shows the share in bytes, before any lowering.

## Evidence

The kernel's log of the kill: `rsort` at 50.5 GB resident, 20 kB of 8 GB swap
free, and the model server killed at 38.9 GB. The arithmetic is pinned by
`a_share_of_ram_gives_way_to_what_is_already_running` in `sandbox/memory.rs`.
