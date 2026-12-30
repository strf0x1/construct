# 0108 — A model entry carries its own wire settings

Status: accepted. 2026-12-30. Extends 0027 (endpoints are resolved) and 0082
(effort). Step 1 of proposal 9.

## Context

Sampling, thinking and tool-call salvage could be set per provider only. A
local router serves several model families from one url, and each has its own
chat template, recommended sampling and parser faults. A setting that fixed one
model changed all of them. The workaround was a provider per model, with the
same url repeated.

## Decision

- `[models.<id>]` and `[providers.<name>.models.<id>]` take `temperature`,
  `top_p`, `min_p`, `presence_penalty`, `reasoning`, `reasoning_effort`,
  `template_thinking`, `prefilled_think`, `salvage_tool_calls` and `extra_body`,
  flat beside `dialect` and `cache`.
- All but `temperature` are laid over the provider's when the endpoint is
  resolved (`ModelEntry::tune`), so the main loop, summaries, the learning pass
  and the hub's proxy get them alike. `temperature` is a top-level setting and
  follows `max_tokens` through `select_model`.
- `extra_body` merges table by table. Any other value replaces the provider's.
  A boolean can be turned off as well as on.
- Settings about the server and not the model stay on the provider:
  `stream_usage`, `prompt_cache_key`, the timeouts and `headers`.
- An entry with its own `base_url` starts from default settings, as before
  (ADR 0027), and then takes its own.

## Consequences

- Two models of one provider with different settings are two endpoints, so a
  switch between them, or a summary by the other, opens a new client.
- Code that needs a wire setting must read `Config::endpoint()`, not
  `Config::provider`, which is only what the top level declares. Compaction's
  output cap for a session without thinking read the latter, so it missed an
  effort set on a named provider. It is fixed here.
- A peer behind a hub gets the settings the hub applies to the request. Those
  that act on the reply (`prefilled_think`, `salvage_tool_calls`) are not sent
  to the peer; that was already so for provider settings.

## Evidence

`models::tests::an_entrys_wire_settings_cover_its_providers_and_leave_with_the_model`
and, in `crates/construct-dev/tests/providers.rs`,
`two_models_of_one_provider_send_their_own_settings`.
