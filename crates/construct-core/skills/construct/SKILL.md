---
name: construct
description: Configure construct: settings, MCP, sandbox, scripts.
---

# construct

construct is a single-binary coding agent harness: one model loop over
in-process tools, its own settings and learning stores under
`$CONSTRUCT_HOME`, and a sandbox around tool work. This skill is built in and
describes the running version.

## Settings and edits

- Settings live in `$CONSTRUCT_HOME/config.toml` (default
  `~/.construct/config.toml`) and in the current project's kit at
  `$CONSTRUCT_HOME/projects/<id>/config.toml`. The project file wins over the
  global one for scalars, and its allow/deny lists add to the global lists so
  it cannot erase a global refusal; the environment overrides both. Use the
  global file for "everywhere" and the project file for "here". A repository's
  `.construct/config.toml` is never loaded as settings.
- Edit the file with the `edit` tool at its path (read it first), never by
  writing a snippet into the repository or redirecting a shell command into
  the file. The edit is brokered per setting: changes that apply are written,
  changes that widen access ask the user with a diff, and locked changes are
  refused. Hidden secret values stay hidden when the file is shown.
- The reference is generated from this binary, made when you read it with the
  `skill` tool (`name: construct`, `file: reference/<topic>`):
  - `reference/settings` — every key, type, default, doc, edit class, and
    current value with the layer that set it.
  - `reference/tools` — this build's tools and groups.
  - `reference/mcp` — every `[mcp.<name>]` field and what it opens.
  - `reference/scripts` — the `ctx` API and reachable tool schemas as TypeScript
    declarations.
- Do not rely on remembered key names, defaults or tool names from another
  version: read the reference topic.

## Guides

- `guides/mcp.md` — add an MCP server, including translating the `mcpServers`
  JSON block most READMEs show.
- `guides/providers.md` — add a named provider or local endpoint.
- `guides/sandbox.md` — widen the sandbox narrowly: answer once, then for the
  session, before writing a setting; prefer one folder over turning it off.
- `guides/scripts.md` — write and propose a project tool or wake script.
- `guides/project-vs-global.md` — which state is global and which belongs to
  this project.

Read the reference topic a guide names for exact keys, fields, defaults and
edit classes.
