---
title: Quick start
---

# Run your first session

Give construct a tiny project and ask it to find the test command. You’ll see which file it reads and how to resume the conversation.

[Install construct](install.md), then pick one model connection. For OpenRouter, follow the keyring steps below. For a server you already run, [connect a local model](#a-first-local-endpoint), then come back to [the sample project](#start-the-tui).

## Store a key

OpenRouter is the default endpoint. Its key is read from the environment first and then from the OS keyring. Store it once:

```sh
construct secrets set OPENROUTER_API_KEY
```

The command prompts on stdin when the value is omitted, so the key does not land in your shell history. It prints `stored OPENROUTER_API_KEY in the keyring`.

```sh
construct secrets status
```

`status` shows which keys resolve without printing their values. Check that `OPENROUTER_API_KEY` resolves before continuing. A hosted model may charge for requests.

## Start the TUI

Create a temporary project with one file. Keep this shell open so you can return to the same directory.

```sh
project=$(mktemp -d) && cd "$project" &&
  printf '%s\n' 'Run tests with make check.' > README.md
```

Run `construct` in that directory. For a local model, use `construct --model local/MODEL_ID` instead, replacing `MODEL_ID` with an ID from your server.

Try this prompt.

> How do I run the tests? Read the project instructions and quote the line that tells you. Don’t run the tests or change files.

Look for a tool call that reads `README.md`. The answer should cite `make check`. The sample has no test suite, so you can tell whether the agent followed the instructions.

Type `/status` to see the session ID. Type `/quit`, then run `construct -c` in the same directory. Ask “Which file gave you that command?” to check that the conversation came back.

## Find your way around

Useful first commands inside the TUI:

| Command | What it does |
| --- | --- |
| `/help` | List commands, keys, and installed skills. |
| `/model` | Open the model picker, or switch to `/model <id>`. |
| `/models <query>` | Search the endpoint's model list, with context window and price when the endpoint states them. |
| `/status` | Show the session id, journal, and token totals. |
| `/mode` | Show or set the permission mode: `default`, `auto`, or `strict`. |
| `/resume` | Browse saved sessions in this directory, or resume one by id. |
| `/quit` | Exit. |

The default permission mode is `default`: routine work in the workspace runs without a prompt, and anything outside it asks. `auto` also allows benign reads outside the workspace, and `strict` asks before most shell commands and outside paths. The sandbox is on in every mode.

### Review an edit

Click a finished edit's header to see the changed lines and up to three lines of context on each side. Removed lines use the old line numbers. Additions and context use the new ones. Click the edit totals above the input while idle to open or fold all edits together.

Press **Alt+O** to toggle all tool output or **Ctrl+O** to inspect a single call. While edit controls are visible, use Shift-drag to select text in terminals that support it. Set `CONSTRUCT_EDIT_MOUSE=off` to keep native mouse selection throughout. Set `CONSTRUCT_CODE_BG=off` to use your terminal's background for code and patches.

## Run one prompt headless

```sh
construct run "Read README.md and print only the test command."
```

Expect `make check` in the sample project. This starts a separate session, prints the answer and exits. If you chose a local model, put `--model local/MODEL_ID` before `run` again.

Try these in a real repository.

```sh
construct run --json "list the top-level directories"   # every event as a JSON line
construct run --no-learn "what does src/main.rs do"      # skip the learning pass
git diff | construct run -                               # read the prompt from stdin
```

`--json` is for scripts and harnesses. `--no-learn` skips the background learning pass at the end of the run. A prompt of `-`, or no prompt with stdin not a terminal, reads stdin.

Headless runs cannot ask a permission question. An action that would prompt in the TUI is denied with a message saying it cannot prompt in a headless run. Use `--mode auto` to allow benign outside reads, or add an explicit rule in `[permissions] allow`; see [Permissions](permissions.md).

## Continue and resume

```sh
construct -c
```

`-c` or `--continue` opens the newest session started in this exact directory. It works in the TUI and in `construct run`.

```sh
construct --resume            # browse sessions; needs a terminal
construct --resume <id>       # open one by id, including headless
```

Bare `--resume` opens the session browser and requires an interactive terminal. `--resume <id>` works anywhere. Inside the TUI, `/resume` opens the same browser and `/rename <title>` gives the current session a name. A resumed session restores its transcript, compacted context, accounting, and the model and provider it used. `--model` overrides that model for the run.

## Choose a model

A model selector is `provider/id`. With no named providers, a bare id goes to the default endpoint:

```sh
construct --model anthropic/claude-sonnet-4
construct -m openrouter/free
```

`--model` overrides the model for one run. Inside the TUI, `/model <id>` switches the running session, and `/model` with no id opens the picker. The picker groups models by provider and marks a provider that did not answer at startup.

```sh
construct models qwen
construct models --refresh --limit 50
```

`construct models` searches the selected endpoint's model list. On OpenRouter it shows context windows and prices. `--refresh` fetches again even when the cached list is fresh.

## Where things live

Everything construct owns is under `$CONSTRUCT_HOME`, default `~/.construct`:

| Path | Contents |
| --- | --- |
| `~/.construct/config.toml` | The configuration file. |
| `~/.construct/projects/<id>/journal.sqlite` | Every session run in that project. |
| `~/.construct/projects/<id>/NOTES.md` | Project notes construct learned. |
| `~/.construct/memory/` | `USER.md` and `MEMORY.md`. |
| `~/.construct/skills/` | Skills construct wrote or you installed. |
| `~/.construct/spill/` | Large tool outputs spilled out of the context. |
| `~/.construct/jev.log` | Classifier records, when the classifier runs. |

A project id is the repository name plus a short hash. A repo is identified by its `origin` remote when it has one, so two clones share a journal; outside a repo, the directory path is the identity.

`construct config` prints the config path, the effective settings, and a provenance line for each value that came from the environment or a stamped layer.

## Sessions and the journal

`/status` shows the current session id. From a shell:

```sh
construct sessions show <id>     # readable transcript, found in any project's journal
construct sessions export <id>   # JSONL in the old sessions/<id>.jsonl shape
```

`sessions show` searches every project journal for the id. `sessions export` reads the journal for the current directory's project, so run it from that project. The agent can also query its own history with the read-only `journal_query` tool, which is enabled with `enable_tools` in a session.

## A first local endpoint

Any OpenAI-compatible server can be added as a named provider. The common local cases are llama.cpp (`http://127.0.0.1:8080/v1`), vLLM (`http://127.0.0.1:8000/v1`), and Ollama (`http://127.0.0.1:11434/v1`).

```sh
construct providers add local --url http://127.0.0.1:8080/v1
construct providers test local
construct providers
```

Use a model ID from the local catalog in place of `MODEL_ID`. Start the session from your project directory with `construct --model local/MODEL_ID`.

`providers add` saves the server in `$HOME/.construct/config.toml`. A loopback server gets no key by default. Check the three results from `providers test` separately. If the server lists models and answers a prompt but fails the tool call, try a model with tool support before starting the sample project.

If the server is on another machine, name the secret that holds its key:

```sh
construct providers add gpubox --url http://10.0.0.5:8000/v1 --key-secret GPUBOX_API_KEY
construct secrets set GPUBOX_API_KEY
construct providers test gpubox
```

Then select `gpubox/<model>`. `construct providers` lists every provider with its url, dialect, key name and cached models. [Providers](providers.md) has the full configuration reference.
