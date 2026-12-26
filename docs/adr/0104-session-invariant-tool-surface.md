# 0104 — Freeze the default tool surface before request one

Status: accepted. 2026-12-25.

## Context

Issue #187 asks for the complete available tool surface before the first
request and for serialized definitions that remain session-invariant. ADR
0063 measured that growth in the leading `tools` array invalidates the provider
prefix cache; ADR 0081 removed per-turn routing but left optional groups lazy.
A fixed surface therefore needs to include MCP tools and script-provided tools
through their existing policy paths, not just the built-in everyday groups.

## Decision

1. The default `[tools] initial` is `["all"]`. Before request one, the agent
   enables every available catalog group and starts configured MCP servers
   sequentially through `Catalog::start_mcp`, preserving sandbox, permission,
   secret and shutdown handling. It then serializes the tool definitions once
   and stores them on the `Agent`.
2. Every later request borrows those serialized definitions. `enable_tools`
   remains available as an idempotent compatibility tool, but in a fixed
   session it does not add groups or change the wire list. Failed MCP starts
   emit an error event and are omitted from the fixed session's catalog rather
   than being retried into a different schema later.
3. Once frozen, live-script refreshes and MCP config reloads do not mutate the
   active catalog or definitions; those changes take effect in a new session.
   Provider-specific exceptions for optchat, vision aging, reasoning shaping
   and compaction remain unchanged.
4. An explicit custom initial list, including `[]` and the former everyday
   list, retains lazy group growth for deliberate small-model and benchmark
   experiments. The default fixed behavior is not a removal of that path.

## Consequences

The first request is larger and may start every configured MCP server, but the
default session no longer pays a tool-prefix cache miss when a group is enabled
later. Small models can opt into a smaller custom initial list. MCP startup
failures are visible before request one, and MCP config edits require a new
session in a fixed session. Golden request snapshots change intentionally.

## Evidence

Issue #187 and the historical tier-1/tier-2 measurements in ADR 0063 motivate
the change; those measurements predate this implementation and are not new
verification of it. Deterministic coverage is in
`crates/construct-dev/tests/e2e.rs` (`first_request_has_the_complete_tool_surface_and_the_prompt_indexes_skills`
and `tools_initial_keeps_the_tool_list_and_the_prompt_cache_stable`), with MCP
lifecycle coverage in `crates/construct-dev/tests/mcp.rs` and
`crates/construct-dev/tests/mcp_http.rs`. No new real-provider benchmark is
claimed here.
