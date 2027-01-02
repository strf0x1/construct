---
title: Providers
---

# Providers

Use OpenRouter for a first hosted session or point construct at an OpenAI-compatible server you already run. For example, with Ollama running on its usual local port and a model installed, run these commands once.

```sh
construct providers add ollama-local --url http://127.0.0.1:11434/v1
construct providers test ollama-local
```

Check the model list, reply and tool call separately. A server can answer a chat prompt even when the selected model can’t use tools. Use `construct providers` to find the model ID, then start `construct --model ollama-local/MODEL_ID` with that ID.

A provider is a named endpoint. It has one base URL, one optional key secret, one dialect, and its own model catalog. Requests carry the key of the provider they go to and no other.

## The default endpoint

The top-level `base_url`, `model`, and `api_key_secret` fields are the implicit provider named `default`. Defaults:

```toml
base_url = "https://openrouter.ai/api/v1"
model = "openrouter/free"
api_key_secret = "OPENAI_API_KEY"
```

That endpoint's key is looked up under `OPENAI_API_KEY`, then `OPENROUTER_API_KEY`. This fallback belongs to the default endpoint alone; a named provider sends only the key its own table declares.

To run a single OpenAI-compatible endpoint without named providers, set the top-level fields:

```toml
base_url = "http://127.0.0.1:8080/v1"
model = "qwen3-coder"
api_key_secret = ""        # no key at all; omit the line to look up OPENAI_API_KEY
```

`CONSTRUCT_BASE_URL` and `CONSTRUCT_MODEL` override the file for one process. They are useful for a one-off run, a scripted model, or a test.

## Named providers

Add a `[providers.<name>]` table. Names use letters, digits, `-`, and `_`; `default` is reserved for the top-level endpoint.

```toml
[providers.local]
base_url = "http://127.0.0.1:8080/v1"

[providers.openrouter]      # a built-in preset: no base_url needed
```

A provider with no `api_key_secret` gets one by rule:

- A loopback URL (`localhost`, `127.0.0.1`, `[::1]`, `*.localhost`) gets no key.
- Any other URL uses `<NAME>_API_KEY`, uppercased with `-` changed to `_`. `gpubox` becomes `GPUBOX_API_KEY`.
- `api_key_secret = ""` explicitly means keyless.

`openrouter` is the only built-in preset. It supplies `https://openrouter.ai/api/v1` and `OPENROUTER_API_KEY`, and is present only when its table is declared. A key that happens to resolve does not move existing requests to it.

## Model selection

A selector is `provider/id`. A first segment that names a configured provider picks that provider and the rest is the id it receives:

```toml
model = "local/qwen3-coder"
```

A selector without a matching provider is a bare id. construct resolves it to the one provider whose catalog lists it; if none lists it, it goes to the default endpoint. An ambiguous bare id is refused with the candidates listed, before any request is sent. Resolution never depends on whether a model list has been fetched.

Under the `openrouter` provider, OpenRouter's own ids are preserved. Because OpenRouter ids are always `vendor/model`, a rest with no `/` is one of OpenRouter's routers: `openrouter/free` is the id `openrouter/free`, while `openrouter/anthropic/claude-sonnet-4` sends `anthropic/claude-sonnet-4`.

### In the TUI

- `/model` opens the picker. It groups models by provider and marks a provider that did not answer at startup.
- `/model <id>` switches the running session to that selector.
- `/models <query>` searches the selected endpoint's model list. On OpenRouter it shows each model's context window and price.
- `/status` shows the current model and which source supplied its context window.

`construct --model <id>` and `-m <id>` override the model for one launch.

## Local servers

```sh
construct providers add local --url http://127.0.0.1:8080/v1
construct providers test local
construct --model local/qwen3-coder
```

`construct providers add` probes the URL, guesses how to read its models, and appends the table to `$CONSTRUCT_HOME/config.toml`. Pass the URL up to and including `/v1`; a trailing slash is removed. If the server wants a key, use `--key-secret NAME`; `add` writes the table and names the `construct secrets set` command rather than taking the value itself.

Useful flags:

```sh
construct providers add gpubox --url http://10.0.0.5:8000/v1 --key-secret GPUBOX_API_KEY
construct providers add ollama --url http://127.0.0.1:11434/v1 --discover ollama
construct providers add vllm --url http://127.0.0.1:8000/v1 --discover vllm
construct providers add bare --url http://10.0.0.9:8000/v1 --discover off
```

`--discover` accepts:

| Value | What construct reads |
| --- | --- |
| `openai` | `GET /models`. The default. |
| `vllm` | The OpenAI shape; accepted as an alias for `openai`. |
| `llama.cpp` | `GET /models` plus `/props` for the loaded model's context. |
| `ollama` | `/api/tags` and `/api/show`. |
| `off` | Nothing. The provider is added without a probe. |

`construct providers test <name>` prints one line per check: the model list, a short reply, and a tool call, each timed. It exits nonzero if any check failed, which separates a server that lists models but cannot call tools from one that is down. `--model <id>` chooses the id to try; the default is the provider's first catalogued model, then the first model it lists.

`construct providers` with no subcommand, or `providers list`, is offline: it reads config, secret names, and cached model lists. It shows each provider's URL, dialect, key status, cached model count, and the time and reason of the last failed fetch, without contacting the server.

## Check how a model works with tools

A server can answer every request and still drop the model's reasoning, lose part of a tool call, or read the whole prompt again on each step. `construct doctor` looks for these faults in one model:

```sh
construct doctor --model local/qwen3-coder
```

| Check | What it finds |
| --- | --- |
| `reply` | Whether the model answers, and whether its thinking arrives in its own field. |
| `thinking` | Whether thinking can be turned off, and which setting does it. |
| `history` | Whether the chat template shows the model its past tool calls. |
| `reasoning` | Whether the template shows the model its past reasoning, also after a reminder from construct. |
| `parallel` | Whether several tool calls in one reply all arrive. |
| `arguments` | Whether text in a tool call arrives exactly, including quotes, backslashes and tool-call tags. |
| `types` | Whether arguments keep the types their tool declares. |
| `cut-off` | Whether a tool call that hits the output limit is reported as cut off. |
| `cache` | How much of the prompt the server reuses on the next turn. |

Each check is `ok`, `WARN`, `FAIL`, or `unknown` when the server does not report enough to tell. The command exits nonzero on a `FAIL`. It prints the settings it suggests and never writes them. `--json` prints the findings for a script.

It sends about 18 requests, under 15,000 prompt tokens in total. On a server that loads models on demand, it can unload the model in use.

## Settings for one model

A server often runs several model families that need different settings. A model entry can set its own, laid over its provider's:

```toml
[providers.local]
base_url = "http://127.0.0.1:8000/v1"
top_p = 0.95

[providers.local.models."qwen3-coder"]
temperature = 0.7
salvage_tool_calls = true

[providers.local.models."qwen3-coder".extra_body]
top_k = 20
chat_template_kwargs = { preserve_thinking = true }
```

An entry takes `temperature`, `top_p`, `min_p`, `presence_penalty`, `reasoning`, `reasoning_effort`, `template_thinking`, `prefilled_think`, `salvage_tool_calls`, and `extra_body`, besides its limits. What it leaves out comes from the provider, or from the top level for `temperature`. In `extra_body`, a table adds to the provider's table of the same name, and any other value replaces the provider's.

## Context windows

A model's context window is chosen in this order:

1. The model entry's own `context_window`.
2. The provider's `context_window`.
3. The value discovered from the server.
4. The top-level `context_window` (default `131072`).

A window stated in a provider overflow error still wins for that session. `/status` names the source, so a local server that does not state a window can be given one explicitly:

```toml
[providers.local]
base_url = "http://127.0.0.1:8080/v1"
context_window = 32768
```

llama.cpp's `/props` describes only the loaded model. Its `n_ctx` caps a listed model only when `/models` lists one model, or one whose id is the loaded alias.

## A complete example

```toml
model = "local/qwen3-coder"

base_url = "https://openrouter.ai/api/v1"
api_key_secret = "OPENAI_API_KEY"
context_window = 131072

[providers.local]
base_url = "http://127.0.0.1:8080/v1"
discover = "llama.cpp"
context_window = 32768

[providers.gpubox]
base_url = "http://10.0.0.5:8000/v1"
api_key_secret = "GPUBOX_API_KEY"
discover = "vllm"
context_window = 65536

[providers.openrouter]

[permissions]
mode = "auto"

[sandbox]
mode = "workspace"
network = "on"
memory_max = "50%"
```

The top-level endpoint is still `default`, but `model` selects `local/qwen3-coder`, so requests go to the local server. `construct providers` shows all three. Switching to `gpubox/<id>` or `openrouter/<id>` changes only the endpoint and the key sent.

The design is recorded in ADR 0027 in the repository (`docs/adr/0027-named-providers.md`).
