---
title: Overview
---

<div class="construct-masthead">construct &nbsp; / &nbsp; Field guide</div>

# Start with one machine.

Open a terminal in a project. Ask construct to find the test command, explain a failing build or review your changes. Watch which tools it uses and pick up the same session tomorrow.

[Run your first session →](quickstart.md){ .md-button } &nbsp; [Connect a Raspberry Pi ↗](peers/walkthrough.md)

## Install

On Linux or macOS, run this once.

```sh
curl -fsSL https://construct.sprawlcommons.com/install.sh | sh
```

The installer checks the download and puts one binary in `$HOME/.local/bin`. It leaves your shell profile alone. [Check supported systems or install manually](install.md).

## What do you want to do?

<div class="routes" markdown="1">

[**Use a local model** Point construct at a server you already run and test a tool call.](quickstart.md#a-first-local-endpoint)

[**Work across machines** Switch from your laptop to a Pi or ask one agent to coordinate both.](peers/index.md)

[**Watch a build log** Give an agent a reason to wake up when something fails.](features/wakes.md)

[**Teach a release routine** Save project conventions and reuse a sequence of steps.](features/skills-memory.md)

</div>

## Before you hand over a task

Start in the directory you want the agent to work in. Use [permissions](permissions.md) to decide when it should ask you first. Store provider keys in the [keyring](secrets.md). A hosted model receives the conversation and tool results, so choose a [provider](providers.md) appropriate for your project.

## How a run works

1. Construct reads your settings, selects a model and opens the project journal. Run `construct config` to see which settings took effect.
2. The model starts with core tools and an index of available skills. It can enable more tools as the task changes.
3. Construct uses an OS sandbox for shell commands and MCP servers. [Check what happens if shell isolation is unavailable](permissions.md#when-shell-isolation-is-unavailable). The journal records tool calls and permission decisions as you work.
4. When the session ends, construct checks whether there’s enough evidence to [save a lesson](features/skills-memory.md).

## Requirements

Use Linux or macOS on a [supported target](install.md#supported-targets). Linux needs kernel 5.13 or newer for the sandbox. The glibc build needs glibc 2.35 or newer. There’s no native Windows build.

## Check your setup

```sh
construct --help
construct config
```

The first command lists what your build supports. The second shows active settings and their sources. If a command is missing, [compare builds](build.md). For connection or sandbox errors, see [troubleshooting](troubleshooting.md).
