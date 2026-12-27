# 0105 — Withhold credentials from tools by name and value, with an allow list

Status: accepted. 2026-12-27.

## Context

Tools start with construct's environment minus its credentials (ADR 0004,
0010). The filter removed any variable whose name contained `KEY`, `TOKEN`,
`AUTH`, `SESSION` and five other marks. That was wrong in both directions:

- It withheld harmless variables: `KEYBOARD_LAYOUT`, `GIT_AUTHOR_NAME`,
  `MAX_TOKENS`, `TOKENIZERS_PARALLELISM`. A command saw them as unset.
- It passed credentials under other names: `DATABASE_URL` with a password in
  it, `GITHUB_PAT`, `MYSQL_PWD`.

There was also no way to give a command a credential it needs (`NPM_TOKEN` to
publish) short of putting it in a file.

Passing everything and relying on redaction was the alternative. Redaction
only cleans what the model reads. The network is open by default, so a
command could still send a credential elsewhere.

## Decision

1. `sandbox/env.rs` judges a variable by name, then by value. Marks that begin
   ordinary words (`AUTH`, `SESSION`, `KEYS`) must be a whole word; `KEY`,
   `TOKEN` and `COOKIE` must end one, so `GHTOKEN` still matches; marks
   nothing harmless carries (`SECRET`, `PASSWORD`) match anywhere, so
   `PGPASSWORD` does too. Purely whole-word matching would have let those two
   through.
2. A value with the form of a credential (`guard::is_credential`: key
   prefixes, JWTs, private keys, URLs with a password) or equal to a secret
   construct resolved is withheld whatever its name. `*_PROXY` is exempt from
   the value check: without it no command reaches the network.
3. `[sandbox] allow_env` passes exact names to shell commands. Adding one is
   a grant, so an agent's edit asks the user. The values join the redactor's
   vault. MCP servers don't inherit it; they have `secrets` (ADR 0010).
4. `SSH_AUTH_SOCK` and Deck's control variables are never passed, and listing
   one is a config error. They let a command act as the user elsewhere.
   Whether tools should ever reach the ssh agent is a separate decision.
5. Withholding is visible: a command that expands a withheld name is told so,
   and `construct config` lists the names.

## Consequences

Commands see the environment the user expects more often, and credentials
under unusual names are caught.

The value check withholds variables that used to pass. A test suite that
reads `DATABASE_URL`, or a `PIP_INDEX_URL` with a password, needs an
`allow_env` entry. The note appears only when the command itself names the
variable, so a program that reads one internally fails without it;
`construct config` is the place to look.

A random credential under an ordinary name still passes, as does a password
in a proxy URL. Variables that reach a user service (`DBUS_SESSION_BUS_ADDRESS`,
`SESSION_MANAGER`, `XAUTHORITY`, a keyring's socket) stay withheld, though the
user may allow them.

Revisit if the network becomes blocked by default, which would remove most of
the reason to withhold.

## Evidence

In 506 recorded shell commands, none expanded a name the old filter withheld,
so the harm was to programs reading the environment, not to scripts.
Unit tables in `sandbox/env.rs`; end to end in
`construct-dev/tests/secret_boundary.rs`, `honest_results.rs` and
`config_edit.rs`. No real-model bench was run.
