---
id: setup
status: verified
surfaces: [tui]
depends: [crates/construct-core/src/setup.rs, crates/construct-tui/src/overlays/setup, crates/construct-core/src/llm/discover.rs, crates/construct-core/src/llm/overlay.rs]
verified_at: 500f3142
verified_deps: 5551abce7aa7a172
---
# First-run setup

`/setup` opens a box over the transcript that adds a model provider without hand-editing `config.toml` or restarting (#516). It probes the known local inference servers (Ollama, llama.cpp, LM Studio, vLLM) in the background — the box says `looking for local servers…` until the first result lands — and lists what it found, each with its model count, beside a trailing `type a url` row. Typing any url (or picking a probed server) and pressing enter adds it: the box closes, the worker probes the url, writes `[providers.<name>]` into `config.toml` in place, caches the model list, and a green notice says `added <name> · <n> models · /model to switch`. A machine with no endpoint that can serve a model opens the box on its own; a keyless endpoint, one whose declared key resolves, a local `default`, or a hub peer's gateway is a way, and a named provider counts even with no model of it selected (#563). The new provider is usable at once — `/model` lists its models — with no restart; and a machine whose selection could not serve lands its new session — at startup, or straight after the add — on the first listed model whose endpoint can, a notice naming it, with no "no API key" error for a machine that has a provider that works.

## Sub-features

- `setup-open` `/setup` (also in the `/` palette) opens the box; a machine with no endpoint that can serve a model — selection unreachable, no keyless provider, no provider whose key resolves, no local `default` — opens it on launch (#563). `esc` closes it and it takes every key while open.
- `setup-probe` the box probes the local servers concurrently while it is open; `looking for local servers…` shows until the first result, then the found servers fill the list (name, model count), keeping what is typed and the highlighted row.
- `setup-add` enter on a probed server adds it under its own name; the trailing `type a url` row — or typing any character, or pasting — starts a url, and enter adds it under a derived name (the host's first label, or `local` for a bare address, made unique). A url without a scheme gets `http://`, and one without `/v1` is probed with it first (ADR 0103), so `192.168.1.5:8000` is enough. The add refuses a taken name, a server that does not answer, and a table that would not load, leaving `config.toml` as it was.
- `setup-keyless` a loopback, LAN or tailnet address needs no key, and neither does any server whose model list answered with no key sent: it is written with `api_key_secret = ""`, so the box does not come back next launch (ADR 0103). Any other gets `<NAME>_API_KEY` as its secret name, never the key itself; a preset and OpenRouter keep theirs.
- `setup-use` the added provider is laid under the catalog at once, so `/model` switches to it without a restart; the green notice names it and the model count. On a machine whose selection cannot serve, the add also ends in a working shell: the new session lands on the first listed model whose endpoint can — usually the provider just added — and a `model → …` notice names it (#563).

## How to get to it (user POV)

- Type `/setup` in the TUI (it is also in the `/` palette). On a fresh machine with no reachable model it opens by itself.

## Done when

- The box lists the probed local servers and `type a url`; adding one writes `[providers.<name>]` into `config.toml` (keyless for a local address or a server that listed models without a key) and caches its model list; a green notice names the new provider; `/model` can switch to it without restarting.

## Driving it

Preconditions:

- Baseline state plus the recipe's `setup.sh`, which starts a second scripted endpoint on a fixed loopback port (the "local server" to add); drive.sh's own mock stays the session's endpoint. Recipe: `.agents/skills/verify-construct/recipes/setup`.

- **Open and add.** Drive: `wait "ask construct"`, `type /setup`, `key enter`, `wait "type a url"`, `expect "add a provider"`, `paste 127.0.0.1:18471`, `wait "127.0.0.1:18471"`, `key enter`, `wait "added local"`. Expect: the box shows the probing line and `type a url`, then a green `added local · 2 models · /model to switch` notice.
- **Second view.** The recipe's `check.sh`. Drive: `.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/setup`. Expect: `ok: keyless [providers.local] -> box in config.toml; model list cached` — `config.toml` gained a keyless `[providers.local]` pointing at the added url, and its models were cached.
- Contract: `crates/construct-dev/tests/providers.rs` (`providers_add_probes_writes_one_table_in_place_and_refuses_what_would_break`, `a_loopback_provider_gets_no_key_and_a_missing_key_names_the_provider`, `a_keyless_provider_serves_when_the_selected_model_cannot`, `adding_a_provider_from_the_box_lands_the_session_on_it`, `a_bare_address_pasted_into_the_box_is_added_and_the_box_stays_shut_after`) and the `crates/construct-core/src/setup.rs` unit tests.

## Gotchas

- The recipe's add url is a fixed port (`18471`) because the drive script is static; `setup.sh` starts that endpoint and `teardown.sh` stops it.
- The probe only checks the known local servers' fixed ports, so the recipe's endpoint is reached by typing its url, not by the probe.