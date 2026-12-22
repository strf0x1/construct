# 0103 — A local or proven-keyless provider takes no key; setup forgives the url

Status: accepted. 2026-12-21. Amends ADR 0027 decision 2 (key defaults) and
the first-run setup of #516 and #563.

## Context

First-run setup (#516) promised that "a loopback or LAN url needs no key"
(`docs/feature-map/setup.md`, `setup-keyless`). Only half of construct kept
that promise. The local `default` endpoint used `endpoint::local` (loopback,
RFC1918, link-local, the tailnet CGNAT range, IPv6 unique-local), but a named
provider with no `api_key_secret` used `endpoint::loopback`. Anywhere else it
fell back to `<NAME>_API_KEY`.

The setup box writes named providers. Typing `http://192.168.1.5:8000/v1` gave
`[providers.local]` with no key line. That provider then waited on
`LOCAL_API_KEY`, which nobody sets, so no endpoint could serve, `needs_setup`
stayed true, and the box opened on every launch with a "missing
LOCAL_API_KEY" error. A keyless server on a hostname (`http://gpubox:8000/v1`)
failed the same way with `GPUBOX_API_KEY`. Most people who run a local
OpenAI-compatible server use no key.

Two smaller gaps made the box rough for a first run. A bracketed paste went to
the composer hidden behind the box, so a pasted url was lost. And the url had
to be exact: `192.168.1.5:8000`, or a url without `/v1`, did not answer.

Options considered for the key default:

- Guess hostnames as local (a `.lan` suffix, a single label). Rejected:
  #516 chose to guess nothing about hostnames, and a hostname that is
  actually public would lose its key.
- Always write `api_key_secret = ""` for a url added in the box. Rejected: a
  hosted provider typed in the box would then send nothing and fail on its
  first chat request, with no hint to set a key.
- Let the probe decide. Adding a provider already lists its models, and with
  no key resolved it lists them unauthenticated. A server that answers that
  has shown it needs no key, whatever its host looks like.

## Decision

1. **A named provider at a local address takes no key by default.**
   `Provider::endpoint` uses `endpoint::local`, the rule the `default`
   endpoint already used, so any address that does not route publicly is
   keyless unless the table names a secret. Hostnames are still never
   guessed.
2. **A probe that answered without a key is recorded as keyless.**
   `setup::add_provider` (behind both the box and `construct providers add`)
   writes `api_key_secret = ""` when all of these hold
   (`setup::proven_keyless`): the user named no key, no key was sent, the
   server listed its models, the name derived a secret, and the provider is
   neither a preset nor OpenRouter. OpenRouter's model list is public but its
   chat is not. A `--discover off` add proves nothing and keeps the derived
   name.
3. **The url is forgiven.** Without a scheme it gets `http://`. Without a
   trailing `/v1`, the `/v1` form is probed first, then the url as typed. The
   first that lists models is written. `/v1` goes first because Ollama and
   llama.cpp answer discovery at the root but serve chat only under `/v1`.
   Unprobed, the url is taken as typed.
4. **The setup box takes the paste.** Like every key, a paste goes to the
   open box: it opens the url line, with control characters and surrounding
   space removed.

## Consequences

- A LAN, tailnet or keyless-hostname server added once stays added. The
  next launch finds an endpoint that serves and opens no box.
- Configs written before this fix: a LAN-address provider with no key line
  works now with no edit. A keyless hostname provider still needs
  `api_key_secret = ""` added by hand, or to be removed and added again.
- A provider on a private address that does want a key must now name its
  secret (`api_key_secret = "..."`). Before, it got `<NAME>_API_KEY` without
  asking. A key sent to the wrong host was never possible: a key still goes
  only to the endpoint that declares it (ADR 0027).
- Risk: a hosted server whose `/models` is public but whose chat wants a key
  is recorded keyless. Its first request then gets a 401 from the server,
  and the fix is one `api_key_secret` line. Revisit if a common provider
  turns out to work this way. The fix would be a preset, as OpenRouter has.
- Still to do: hosted-provider rows (presets) in the box, a masked key field
  after a 401, and choosing the model as part of setup.

## Evidence

- `crates/construct-dev/tests/providers.rs`:
  `a_bare_address_pasted_into_the_box_is_added_and_the_box_stays_shut_after`
  pastes `127.0.0.1:<port>` into the box, checks that `http://…/v1` was
  written and that the session answers, then relaunches and checks that no
  box opens and that neither request carried a key. With the paste routing
  removed it fails: the pasted url never reaches the box.
  `providers_add_probes_writes_one_table_in_place_and_refuses_what_would_break`
  checks that an unprobed hostname keeps `<NAME>_API_KEY` and an unprobed LAN
  address gets none.
- Unit tests: `setup::tests::only_a_probe_that_answered_keyless_on_a_keyed_name_records_keyless`,
  `url_candidates_forgive_a_missing_scheme_and_v1`, the LAN-config case in
  `needs_setup_asks_whether_any_endpoint_serves`, and
  `providers::tests::keys_default_by_preset_by_local_address_and_by_name`.
- `verify-construct` recipe `setup`, which now pastes a bare address: PASS.
