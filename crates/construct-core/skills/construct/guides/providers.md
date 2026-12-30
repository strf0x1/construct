---
depends: [crates/construct-core/src/providers/, crates/construct-core/src/setup.rs, crates/construct-core/src/config.rs]
verified_deps: e24795aa82851875
---
# Add a provider

A provider is a named endpoint with its own URL, key secret name, request
dialect and model list. Read `reference/settings` with the `skill` tool for
the provider fields and their edit classes; do not guess a key name from
memory.

1. Ask for the server URL (up to and including `/v1`) and whether it needs an
   API key. For a documented local server, check its URL and whether it needs
   a key first; a loopback URL is normally keyless.
2. Prefer the CLI when it can reach the server:
   `construct providers add <name> --url <url>` (add `--key-secret <NAME>`
   when it needs a key). It probes the server, writes the provider table and
   names the secret command instead of taking the value.
3. If the server is unreachable or the user wants an explicit table, read
   the file the task calls for (`$CONSTRUCT_HOME/config.toml` for everywhere,
   or this project's `config.toml` for here; see `reference/settings`) and
   edit it with the `edit` tool: add the provider table under the name there,
   using the fields and class shown. Never write a key value into the file;
   name the secret instead.
4. Tell the user how to store the key when one is needed
   (`construct secrets set <NAME>`), and how to select it:
   `model = "<name>/<model-id>"` in settings, `--model <name>/<model-id>` for
   one run, or `/model <name>/<model-id>` in the TUI.
5. To check a provider, `construct providers test <name>` probes its model
   list, a short reply and a tool call. Use `construct providers` to list
   configured providers offline. When a model answers but forgets, repeats
   itself or writes half a file, `construct doctor --model <name>/<model-id>`
   probes its chat template, tool calls and cache, and prints settings to
   suggest. It can unload another model from a server that loads on demand,
   so ask the user first.
