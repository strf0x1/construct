---
title: Tools
---

# Tools

Ask for an answer you can check. In a project with a README, try this in the terminal UI.

> Find the command the README recommends for running tests. Locate the build file that defines it and show me the matching lines. Don’t change files.

Look for a search followed by a file read. If the two sources disagree, ask the agent which command CI actually runs. You can inspect the tool results before deciding whether to run anything.

Construct builds a list of available tools from `[tools]` in your config. The model starts with core tools and common groups. It can enable more as it works.

## The core tools

Six tools are always present, in this order:

| Wire name | What it does |
|---|---|
| `bash` | Runs a shell command under the sandbox |
| `read` | Reads a file, with pagination |
| `write` | Writes a whole file |
| `edit` | Applies a targeted change to a file |
| `grep` | Searches file contents |
| `glob` | Finds files by name |

An old journal or a person may still name the shell `shell`; the model only sees `bash`. The search tool is `grep` unless `[tools] search_name` renames it; only the name changes, never the schema, and `disabled` takes the wire name.

## How the model sees them and switches them

The model receives OpenAI function definitions in catalog order. Nothing routes a turn (ADR 0081), and the core group is always in the request. Other groups become available when the model calls `enable_tools` with a `groups` array, or `[tools] initial` names it, or a person runs `/<skill>`, or a session rule applies, such as a project that has skills.

`enable_tools` is not a catalog tool; the agent answers it itself. Its description lists every group the model can switch on, one line each, built from the groups that currently have tools and are not yet enabled. A group only ever grows into the tool list and never leaves it, which keeps a provider's cached prefix warm.

The groups are `web`, `memory`, `skills`, `skill-write`, `history`, `jobs`, `developer`, `peers`, `wakes` and `scripts`, plus `mcp:<server>`. The jobs group also activates when a job finishes. `boundary` and `coordinator` exist only when Deck's runtime supplies them and are never offered here.

`[tools] initial` defaults to `["web", "memory", "history", "jobs"]`. Set `initial = []` to start with fewer tools on small local models. Each entry must be a real group or a configured `mcp:<server>`; a typo fails the catalog build.

## Lean and full

`full` is the default build. `lean` (`--no-default-features --features lean`) contains `web`, `memory` and `skills`. Both have the core six, the web pair, `memory`, `skill` and `skill_manage`, and background jobs still run in lean; only the `job` tool that checks and cancels them is missing. Full adds the `job` and `history` tools, `developer`, the `wake` tool, the `file` and `log` wake sources, code mode and tool scripts (`script`), and the hub and peer tools. In lean, `[tools.codemode]` has no effect because the tool is not compiled in.

## MCP servers

Each `[mcp.<name>]` entry is one stdio server, spawned under the sandbox like a shell command: the workspace policy plus what its entry adds, a credential-free environment plus the secrets it names. The keys are `command` (empty), `args` (`[]`), `env` (`{}`), `description` (one line the model reads in `enable_tools`), `allow_read` and `allow_write` (extra paths on top of `[sandbox]`), `network` (default `true`), `secrets` (names resolved like construct's own and passed to this server only, default `[]`) and `timeout` (default 300 seconds without a response or progress before the call is cancelled).

A server's tools get the wire name `mcp__<server>__<tool>` and are not in the catalog until the server starts, which happens the first time the group is enabled. A server name is 1 to 32 letters, digits, `-` or single `_`.

Adding, editing or removing an `[mcp.<name>]` entry in `config.toml` while a session is running is picked up at the next turn's start, without restarting construct. A newly added or edited server asks through the permission panel (`mcp.add` or `mcp.reload`, showing its full entry) before construct starts it to validate its handshake and tool list; a denied ask, a broken config edit or a server that fails to start keeps the last-known-good server and tools live and records an `mcp` / `reload_failed` note. Removing an entry drops its tools and group without asking. Headless runs deny the approval, as with other operations.

## Tool scripts

The operator can add a tool with a JavaScript file at `$CONSTRUCT_HOME/scripts/tools/<name>.js`; the file name is the tool's name.

```js
export const meta = {
  description: "Count the TODOs under a path",
  schema: { type: "object", properties: { path: { type: "string" } }, required: ["path"] },
};
export async function run(args, ctx) {
  const out = await ctx.tools.call("grep", { pattern: "TODO", path: args.path });
  return `${out.split("\n").filter(Boolean).length} TODOs`;
}
```

Tool scripts are a `ToolSource`: their tools live in the `scripts` group, which appears only while there is one. They reload only at a turn's start, keeping the last version that loaded. A script can call the session's other tools through `ctx.tools` but never another script or `enable_tools`.

A project's own scripts at `.construct/scripts/tools/` are writable by the agent, so they never run directly. The `script` tool has three actions: `list`, `propose` and `remove`. `propose` dry-runs the file and, if it loads, asks a `script.approve` operation question showing the whole source. Only a yes copies the exact bytes into the project's kit at `$CONSTRUCT_HOME/projects/<id>/scripts/tools/`, which is what runs. Editing the project file afterwards changes nothing until it is proposed again. `remove` withdraws an approval without asking, because it only takes a capability away.

## The `[tools]` table

```toml
[tools]
initial = ["web", "memory"]   # override the starting groups
disabled = ["web_fetch"]      # a tool that must not exist, even if asked for
search_name = "grep"          # renames the content-search tool only

[tools.web]
search = "auto"               # Exa, Brave, Tavily, then DuckDuckGo; or name one

[tools.shell]
background_timeout = 1800     # seconds a background command may run

[tools.codemode]
mode = "off"                  # "off", "on" or "only"; see Code mode

[mcp.docs]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "/srv/docs"]
network = false
secrets = ["DOCS_TOKEN"]
```

A name in `disabled` that is not a tool fails the catalog build, so a misspelling is an error rather than a no-op.

## The developer tool

In a `deck` build the `developer` tool exists in the `developer` group, off until enabled. It performs a closed set of git and GitHub operations: `issue_create`, `commit`, `push`, `pr_create`, plus `status`, `stage` and `merge_start` for a linked worktree. Each operation is prepared once and shown in a permission panel with its repository, content and destination before host authentication is used. Approval is per operation: once, for the identical operation this session, or denied. Commits are unsigned and skip hooks, pushes skip hooks and never force, and pull request creation never pushes an existing branch.

The tool never opens a shell escape, so ordinary `bash` keeps its sandbox restrictions. In a Deck VM task with a repository, `push`, `pr_create`, `pr_update` and `pr_review` go through Deck's GitHub gateway, `issue_create` is refused, and construct shows no panel of its own.

## Verify it

`construct manifest` prints what this build and config would run, including a `tools` array:

```sh
construct manifest | grep -A 20 '"tools"'
```

With an empty `[tools] initial` the array is the six core tools; add `"web"` and it grows by `web_search` and `web_fetch`.
