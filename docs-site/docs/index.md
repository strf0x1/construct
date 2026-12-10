---
title: Overview
---

<div class="construct-masthead"><span class="prompt">$</span> <span class="name">construct</span> // docs</div>

# construct

construct is a single-binary agent harness written in Rust. It runs one agent loop against any OpenAI-compatible model endpoint, executes tools inside a sandbox, records each session in a SQLite journal, and runs a learning pass after a session ends.

You install one binary. There is no runtime, no package manager, and no background service. Configuration is one TOML file under `$CONSTRUCT_HOME`, which defaults to `~/.construct`.

## Install

```sh
curl -fsSL https://construct.sprawlcommons.com/install.sh | sh
```

The installer selects a target, checks the release SHA-256, verifies that the binary runs on the machine, and installs to `~/.local/bin`. It never uses sudo and never edits your shell profile. [Install](install.md) covers the targets, the manual archive path, and building from source.

## What you get

- A full-screen terminal UI, started by running `construct` with no arguments.
- Headless runs with `construct run "prompt"`, which print the answer and exit.
- Named providers, so several OpenAI-compatible endpoints can sit side by side and be selected as `provider/model`.
- A sandbox for shell commands and MCP servers: Landlock on Linux, Seatbelt on macOS. Permission modes decide what asks first.
- A per-project journal with resume, export, and read-only SQL queries.
- Skills, memory, background jobs, history recall, MCP servers, and an Agent Client Protocol mode for editors.

## How a run works

1. construct loads `$CONSTRUCT_HOME/config.toml`, then any keys baked into the binary or carried by a stamp, then environment overrides.
2. It resolves the selected `provider/model` to an endpoint and one key, and opens that project's journal.
3. The agent sends a small first request: the core tools, `enable_tools`, and an index of your skills. The model turns on the groups it needs.
4. Shell commands and MCP servers run under the sandbox, with a credential-free environment.
5. Every message, tool call, and permission decision is written to the journal as it happens.
6. When the session ends, a cheap gate decides whether a learning pass is worth running.

Nothing routes a turn in between the model and its tools. The model chooses a tool group or a skill by name, and the tool runs.

## Requirements

Linux or macOS on a supported target; there is no Windows build. Linux needs kernel 5.13 or newer for the sandbox, and the glibc build needs glibc 2.35 or newer. macOS needs a supported macOS release; the build is new and less tested than the Linux one. See [Install](install.md).

## Map of this site

- [Install](install.md): supported targets, installer behavior, manual download, source build.
- [Quick start](quickstart.md): first key, first TUI session, first headless run, resume.
- [Providers](providers.md): endpoints, named providers, model selection, local servers.
- [Secrets](secrets.md): the OS keyring, environment stripping, redaction, protected paths.
- [Permissions](permissions.md): the sandbox boundary and the three permission modes.
- [Features](features/tools.md): tools, code mode, wakes, skills and memory.
- [Hub and peers](peers/index.md): running construct on another machine.
- [Build and bundles](build.md): release builds, feature bundles, stamped peers.
- [Troubleshooting](troubleshooting.md): config and journal locations, model and sandbox errors.

```sh
construct --help
construct config
```

`construct --help` lists the subcommands this binary was built with; `construct config` prints the effective configuration and where each value came from.