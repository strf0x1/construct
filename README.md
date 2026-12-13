# construct

A fast, self-improving coding agent in a single Rust binary.

construct works with any OpenAI-compatible endpoint, runs its tools in a
sandbox, keeps a full record of every session, and learns from what goes
wrong. When a problem comes up more than once, it writes itself a skill or a
memory so it doesn't happen again.

## Install

Linux x86-64 (glibc 2.35 or newer), Linux arm64 (static musl, no libc
needed), or macOS on Apple silicon or Intel:

```sh
curl -fsSL https://construct.sprawlcommons.com/install.sh | sh
```

The installer checks the release's SHA-256, makes sure the binary runs, and
puts `construct` in `~/.local/bin`. It doesn't use sudo or edit your shell
profile. Pass `sh -s -- --version vX.Y.Z` to pin a version, or download an
archive from [Releases](https://github.com/strf0x1/construct/releases).
The documentation is at <https://construct.sprawlcommons.com/docs/>.

The sandbox is Landlock on Linux and a Seatbelt profile on macOS. The macOS
build is new and has had less testing; what it does not do yet is in
[ADR 0028](docs/adr/0028-seatbelt-sandbox-on-macos.md).

Some kernels have no Landlock (Raspberry Pi OS's, for one). There construct
asks before the first shell command whether to run commands without a
sandbox, and the splash and status line say so. Set `[sandbox] fallback =
"off"` to run them without one and skip the question (what an unattended
`construct peer` or `watch` needs, since nobody is there to answer), or
`"refuse"` to never run them. See
[ADR 0086](docs/adr/0086-sandbox-fallback-without-landlock.md).

To build from source:

```sh
cargo build --release -p construct   # target/release/construct
```

## Quick start

Store a key once. `construct secrets set` reads the key from stdin and keeps
it in the OS keyring:

```sh
construct secrets set OPENROUTER_API_KEY   # OpenRouter (the default endpoint)
construct secrets set OPENAI_API_KEY       # any other OpenAI-compatible endpoint
```

Then:

```sh
construct                                   # full-screen TUI in the current directory
construct run "fix the failing test"        # one prompt, headless
construct -c                                # continue the last session here
```

**OpenRouter** works out of the box and gives you the full model browser:
`/models` shows each model's context window and price.

**Local and other OpenAI-compatible servers** (llama.cpp, vLLM, Ollama, LM
Studio, OpenAI itself) are added as named providers. Each has its own url,
key and models, and you can switch between them like any model:

```sh
construct providers add local --url http://127.0.0.1:8080/v1
construct providers test local        # its model list, a short reply, a tool call
construct --model local/qwen3-coder   # or /model local/qwen3-coder in the TUI
```

`add` probes the server, works out how to read its models and context
windows (llama.cpp, vLLM, Ollama or a plain `/models`), and writes a table
into `~/.construct/config.toml`. You can also write it by hand:

```toml
model = "local/qwen3-coder"

[providers.local]                    # a server on this machine needs no key
base_url = "http://127.0.0.1:8080/v1"

[providers.gpubox]                   # another machine: its key is GPUBOX_API_KEY
base_url = "http://10.0.0.5:8000/v1"
discover = "vllm"                    # openai (the default), vllm, llama.cpp, ollama, off
context_window = 32768               # optional: the server's own figure is used otherwise
```

A model is named `provider/id`. A bare id works when only one provider's
catalog has it. Each provider's key goes to that provider only; store it
with `construct secrets set GPUBOX_API_KEY`. `construct providers` lists
them all, and `/model` groups models by provider and marks one that didn't
answer at startup. `[providers.openrouter]` on its own adds OpenRouter as a
named provider too.

For a single endpoint you can still set `base_url` and `model` at the top
of `config.toml` instead. That endpoint's key is `OPENAI_API_KEY`, or set
`api_key_secret = ""` for none. `CONSTRUCT_BASE_URL` and `CONSTRUCT_MODEL`
override them for one run.

For a local server that pre-fills `<think>` and streams the thought as
plain content followed by `</think>`, set `prefilled_think = true` in its
`[providers.<name>]` table (or `[provider]` for a single endpoint).
Construct puts the leading text in its reasoning view immediately.
Structured reasoning still takes precedence, and requests that explicitly
turn thinking off stream their answer as usual.

A model that takes images sees the PNG, JPEG or GIF files `read` opens.
OpenRouter's list says which models do; for a server whose list doesn't,
tag the model yourself:

```toml
[providers.local.models."qwen3-vl"]
tags = ["vision"]
```

Keys come from the environment first, then the OS keyring. `construct config`
shows the config path and the settings in effect.

Type `/` in the TUI to list commands (`/model`, `/skills`, `/memory`,
`/status`, …).

## Features

**Journal.** Each project's sessions are written to a SQLite journal
(`~/.construct/projects/<id>/journal.sqlite`), one row per event: messages,
tool calls, permission decisions, jobs. Resume uses it, `construct sessions`
reads and exports it, and the agent can query its own history with read-only
SQL.

**Images.** In a terminal that speaks kitty's graphics protocol (kitty,
Ghostty, and others; `CONSTRUCT_IMAGES=on` to force it), a PNG the agent
reads is drawn under the tool call. A model tagged `vision` is sent the
image itself for its next few rounds; the journal keeps a reference, and
the bytes stay in `~/.construct/projects/<id>/blobs/`.

**Background jobs.** A shell command can run in the background. The model
gets a job id right away and keeps working. When the job finishes, the agent
picks it up on its own, whether that's a CI watch or a slow test suite.

**Learning.** After a session ends, a background pass looks at what happened.
A cheap gate runs first and decides whether there's anything worth reviewing,
so most sessions cost nothing extra. What it learns becomes capped memory
(`USER.md`, `MEMORY.md`), per-project facts and conventions, or skills that
the agent writes and maintains itself. Anything it keeps is checked first for
credentials and for text that tries to steer the agent.

**Sandbox and permissions.** Shell commands and MCP servers run under
Landlock (Linux) or Seatbelt (macOS), file tools check paths, and the
environment carries no credentials. Three modes decide how much asks first.
`default` keeps the sandbox-first behavior: the working directory, a private
temp dir, and system paths and toolchains are open, and anything else asks.
`auto` also lets benign reads outside the workspace through, but still gates
risky shell commands, writes outside the workspace, and host operations.
`strict` gates every shell command and outside path. Switch with `/mode` in
the TUI, `--mode` at launch, or `[permissions] mode` in
`$CONSTRUCT_HOME/config.toml`. Unambiguously catastrophic commands
(`git reset --hard`, `curl | sh`) ask in every mode.
Path and command rules can allow, force a question, or deny, and a key,
a `.env` value, or a host credential path is never auto-allowable. An
optional local classifier can review gray-zone commands; it is off by
default. The design and evidence are in
[ADR 0083](docs/adr/0083-permission-modes-and-jev-classifier.md).

**Developer operations.** Ask construct to create a GitHub issue, commit staged
changes, push a branch, or open a pull request. A dedicated approval shows the
content and destination before using host authentication, without opening
credential paths to shell commands. Each operation is approved separately.
Commits are unsigned and skip hooks; PR creation never pushes. See
[the operation boundary](docs/adr/0030-approved-developer-operations.md).

**Providers.** Several endpoints side by side, each with its own url, key
and models, selected as `provider/model` anywhere a model is accepted
(`--model`, `/model`, compaction, learning). Context windows come
from the server where it states them, and `/status` says which source set
the window. The design is in [ADR 0027](docs/adr/0027-named-providers.md).

**Compaction.** When history grows past the context window, construct stubs
old tool results first and only then summarizes older rounds. It recovers
from provider overflow errors, and a resumed session replays exactly the
same cuts.

**Tool groups and skills.** The first request stays small: the core tools,
`enable_tools` and a one-line index of your skills. The model switches on
whatever else it needs (web, MCP servers, history, memory) with
`enable_tools`, and loads a skill from the index when one applies. Nothing
routes a turn in between (ADR 0081).

**Tools.** shell, read, write, edit (search/replace or hash-anchored lines),
grep, glob, web fetch and search (Exa, Brave or Tavily), memory, skills,
history, jobs, and any stdio MCP server you configure.

**Editors.** `construct acp` runs construct as an Agent Client Protocol
agent, so editors and other harnesses can drive it.

## Development

[AGENTS.md](AGENTS.md) is the working manual: layout, conventions, tests, and
how to run and drive the TUI against a scripted model without an API key.
Design decisions are recorded in [`docs/adr/`](docs/adr/). The
[benchmark results guide](bench/results/README.md) links to past findings and
explains where to find local run data.

To try a change interactively:

```sh
./scripts/try.py                            # builds, copies a sample project, opens the TUI
./scripts/try.py --project /path/to/project # use a copy of your own project
```

## License

MIT. See [LICENSE](LICENSE).

### Saved sessions

Use `construct --resume` to browse conversations from this directory, or
`/resume` inside Construct. Search by first/latest prompt, a manual name or
ID; Enter opens it, Escape cancels. `/rename <title>` gives the current
session a persistent local name. `construct --resume <id>` and `/resume <id>`
open one directly. `-c` / `--continue` still selects the newest **started**
session in the exact directory; the browser orders by conversation activity.

Resuming restores the full transcript and effective compacted context,
accounting and saved model/provider. `--model <id>` explicitly overrides that
model. Unavailable credentials/providers require a model choice; history is
never silently sent to a different provider. A session has one writer at a
time, and switching requires idle turns and background jobs.

Recovery retains committed journal events. Interrupted tool outcomes are
reconciled or marked unknown without retrying; external effects may already
have happened. Opening history never starts generation. Unrecorded streaming
text, files, shell processes and provider caches are not restored. Bare
`--resume` requires a terminal; use an ID for headless runs.
