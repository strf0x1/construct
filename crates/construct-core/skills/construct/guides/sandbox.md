---
depends: [crates/construct-core/src/sandbox/, crates/construct-core/src/config/class.rs, crates/construct-core/src/config_edit/, crates/construct-core/src/permission/]
verified_deps: 27241297b38bfd63
---
# Widen the sandbox narrowly

Tool work starts inside the sandbox: the working directory, scratch temp
space, system paths and toolchains. When a task needs something outside that,
widen as little as possible.

1. Make the call that needs the path or operation. When it crosses the
   boundary, construct asks the user in the permission panel. Let the user
   choose: `once` allows this call, `session` allows it for the rest of the
   session without writing anything, and `deny` leaves the boundary intact.
   Prefer `session` over changing a setting when the user does not need it
   permanently.
2. If the user wants it kept, read `reference/settings` with the `skill` tool
   for the sandbox place fields and their edit classes. Read the settings
   file for where the user wants it (global `$CONSTRUCT_HOME/config.toml` for
   everywhere, or this project's `config.toml` for here), then use `edit` to
   add the **one folder** or operation that was blocked. Adding a place asks
   the user again with the diff; do not write a config line before the user
   has asked for it to persist.
3. Prefer a narrow folder over a broad root, and always prefer one folder
   over turning the sandbox off. Turning it off (or changing the sandbox
   fallback or network) is a separate grant asked alone, with no session
   option; only suggest it when the user explicitly asks and understands
   that tools then run with their own permissions. Never work around a
   protected root or construct's own home: settings cannot open those, and
   the repository's `.construct/config.toml` is not a settings layer.
4. A command that needs an environment variable construct withheld (its
   result says so) can get it by exact name in `[sandbox] allow_env`. The
   command can then send the value anywhere it can connect, so add only the
   one it needs, and only when the user asks for it.
5. After an approved edit, retry the blocked work. A session grant is live
   at once; a written setting is used by the next session (or immediately
   where the edit says it applies).
