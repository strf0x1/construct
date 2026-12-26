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
   and caches them on the `Agent`.
2. Every later request borrows those cached definitions, and `enable_tools` is
   omitted from the wire in the default complete surface (no-op compatibility
   dispatch remains in `run_tools` if called). Failed MCP starts emit an error
   event once and are omitted from the session's catalog rather than retried on
   subsequent turns.
3. Explicit turn-boundary reloads — approved MCP config edits, MCP
   `notifications/tools/list_changed`, and newly approved project script tools
   — still run at the next turn boundary (never mid-turn) and invalidate the
   cached definitions so the updated tools take effect on the next turn. In an
   ordinary session without reloads, the serialized tool array stays
   byte-identical from request one onward.
4. An explicit custom initial list, including `[]` and the former everyday
   list, retains lazy group growth (with `enable_tools` offered on the wire)
   for deliberate small-model and benchmark experiments. The default complete
   behavior is not a removal of that path.

## Consequences

The first request is larger and starts every configured MCP server up front,
but the default session omits dead `enable_tools` schema bytes and no longer
pays a tool-prefix cache miss for lazy group enabling. Explicit user-approved
MCP or script reloads continue to work at turn boundaries. Small models can opt
into a smaller custom initial list. Golden request snapshots change
intentionally.

## Evidence

Issue #187 and the historical tier-1/tier-2 measurements in ADR 0063 motivate
the change; those measurements predate this implementation and are not new
verification of it. Deterministic coverage is in
`crates/construct-dev/tests/e2e.rs` (`first_request_has_the_complete_tool_surface_and_the_prompt_indexes_skills`
and `tools_initial_keeps_the_tool_list_and_the_prompt_cache_stable`), with MCP
lifecycle coverage in `crates/construct-dev/tests/mcp.rs` and
`crates/construct-dev/tests/mcp_http.rs`. No new real-provider benchmark is
claimed here.
