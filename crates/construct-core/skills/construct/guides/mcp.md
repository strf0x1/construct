---
depends: [crates/construct-core/src/config/mcp.rs, crates/construct-core/src/mcp/, crates/construct-core/src/config/class.rs]
verified_deps: bca1def49ad12a37
---
# Add an MCP server

Read the server's README and find the `mcpServers` JSON block. Most look like
one named object whose value has the program to run, its arguments and any
environment:

```json
{ "mcpServers": { "example": { "command": "npx", "args": ["-y", "pkg"], "env": {} } } }
```

Translate it to the settings file the task calls for: `$CONSTRUCT_HOME/config.toml`
for everywhere, or the current project's `config.toml` for this project only
(the project file wins over the global one for the same server fields; see
`guides/project-vs-global.md`):

1. Read `reference/mcp` with the `skill` tool for every field construct
   accepts and what each one opens. Copy the JSON entry's name to the table
   name and put the entry's `command`, `args` and `env` values in the
   matching fields; drop anything the reference does not list.
2. Never paste credentials or tokens into `env`. Use the reference's secret
   field to name the secrets the server alone receives, and tell the user
   which secret names to store (with `construct secrets set <name>`). Values
   that are already hidden in the settings view stay hidden.
3. Read `$CONSTRUCT_HOME/config.toml`, then use `edit` on it to add or change
   the entry. Adding or changing a server asks the user; do not write it as a
   snippet in the repository for the user to copy.
4. After the edit is approved, tell the user the server is configured. A live
   session reloads MCP entries at its next turn; ask for the server's work
   again if it was not yet started.

If the README only gives a remote/HTTP MCP endpoint rather than a stdio
command, say so instead of inventing a command. The fields in
`reference/mcp` are the only ones this build understands.
