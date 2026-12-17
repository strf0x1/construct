# 0097 — A write where the shell finds its programs is allowed once only

Status: accepted. 2026-12-17. Narrows ADR 0016's answers for one kind of path.

## Context

#554: `brew install` inside the sandbox fails because `/opt/homebrew` is
read-only (`roots::SYSTEM`), and since #553 the user is asked whether to let
the command write there and run it again. ADR 0016 offers every path request
**once**, **for this session** and **always**. For `/opt/homebrew`, or for
`~/.local/bin` where `uv tool install` puts its links, a lasting grant lets
every later command in the session (or, with "always", in every session) plant
a program that the user's own shell runs outside the sandbox the next time
they type its name. That escapes the sandbox, and the answer that opens it
looks like routine housekeeping.

## Decision

- A write request is **once only** when one of its paths is inside, or holds,
  a directory on `PATH` that the session's base policy can't already write
  (`permission::grants::runs_outside`). A `bin` or `sbin` on `PATH` counts as
  its prefix (`/opt/homebrew`, `~/.local`), because what it links to lives
  beside it (brew's `Cellar`, uv's `share/uv/tools`). The prefix is not used
  when it is one level below `/` (`/usr`) or is `$HOME` or above it; then the
  directory itself counts. `/`, relative entries and directories the policy
  already writes (the workspace, `~/.cargo/bin`) don't count.
- Such a request has `PathAsk.once_only` set and no folder.
  `Request::offers()` gives `Once` and `Deny`, so the TUI legend and the ACP
  options both show only those two. The TUI adds a line saying why.
  `Perms::ask_paths` treats a `Session` or `Always` answer to it as a deny,
  as `OperationAsk.once_only` does (#496).
- Reads are unchanged, and so are paths typed into `config.toml`
  (`allow_write` of `~/.local/bin` takes the directory out of the rule,
  because the base policy writes it).
- `PATH` is construct's own, which the sandboxed shell inherits, read when
  the question is asked.

## Consequences

- Installing with brew, `uv tool install`, `pipx` or `npm -g` into a prefix
  on `PATH` asks once per command. That is deliberate. A user who wants the
  agent to keep installing can add the prefix to `[sandbox] allow_write`.
- A program installed somewhere that isn't on `PATH` yet (a new prefix the
  user adds afterwards) is not caught. The rule protects the user's shell as
  it is now, not every future one.
- Revisit if a toolchain keeps its runnable files away from its `bin`'s
  prefix, or if the prompt gains a way to show what one run wrote.

## Evidence

- Issue #554; PR on `fix/554-sandbox-toolchains`.
- `permission::grants::tests::a_write_on_path_outside_the_sandbox_is_once_only`,
  `permission::perms::tests::a_write_where_the_shell_finds_commands_is_once_only`,
  e2e `permission::a_write_under_a_path_directory_is_offered_once_only`, and
  the `permission-once-only` recipe.
