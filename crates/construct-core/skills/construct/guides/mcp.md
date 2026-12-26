---
depends: [crates/construct-core/src/config/mcp.rs, crates/construct-core/src/mcp/, crates/construct-core/src/config/class.rs]
verified_deps: 5c1bdac0787d1e3d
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
   name: for a stdio server, put `command`, `args` and `env` in the matching
   fields; for a remote HTTP server, set `url` (mutually exclusive with
   `command`), plus optional `headers` and `bearer_secret`. For OAuth 2.1 /
   PKCE remote servers, add an `[mcp.<name>.oauth]` table (mutually exclusive
   with `bearer_secret`); the user then authorizes with
   `construct mcp auth <name>` and inspects status with `construct mcp status`.
   Drop anything the reference does not list.
2. Never paste credentials or tokens into `env` or `headers`. Use `secrets`
   (for stdio) or `bearer_secret` (for HTTP `Authorization: Bearer`) to name
   the secrets the server alone receives, and tell the user which secret names
   to store (with `construct secrets set <name>`). Values that are already
   hidden in the settings view stay hidden.
3. Read `$CONSTRUCT_HOME/config.toml`, then use `edit` on it to add or change
   the entry. Adding or changing a server asks the user; do not write it as a
   snippet in the repository for the user to copy.
4. After the edit is approved, tell the user the server is configured. A live
   session reloads MCP entries at its next turn; ask for the server's work
   again if it was not yet started.

The fields in `reference/mcp` are the only ones this build understands.
