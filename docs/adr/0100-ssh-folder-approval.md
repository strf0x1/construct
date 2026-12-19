# 0100 — `~/.ssh` is approvable at the permission prompt

Status: accepted. 2026-12-19. Amends 0016 and 0083.

## Context

A user asked construct's agent to run `ssh skullkid.local`. The sandboxed
`ssh` failed reading `~/.ssh/known_hosts` with `Operation not permitted`, and
the next read would have been the private key. ADR 0016 and 0083 list `~/.ssh`
among the protected host roots that are never offered in a permission prompt,
so the agent had no way to ask and the user had no prompt to approve; the only
way in was typing explicit paths into `config.toml`. Even a folder entry such
as `allow_read = ["~/.ssh"]` did not open `id_ed25519`, because `id_ed25519*`
is also a built-in secret-file pattern and only exact file paths were exempt.

Using one's own SSH keys on request is ordinary work. The user at the keyboard
approving the `~/.ssh` folder is the consent that was missing; the other
protected credential stores (`.gnupg`, `.aws`, `.kube`, ...) keep their
config-only rule.

## Decision

- `~/.ssh` stays in the protected-root list: no `[permissions]` rule, `auto`
  mode, classifier, or default read root opens it.
- A blocked SSH path is offered as the `~/.ssh` folder, not one file at a
  time: a shell command naming it, shell output naming a file under it, and a
  file tool reading a key all resolve to `~/.ssh` for the prompt (a file tool
  may still narrow to the single path). Approving the folder covers `config`,
  `known_hosts` and identity files together.
- `Policy::is_secret_denied` exempts a path under `~/.ssh` when `~/.ssh` (or a
  subfolder of it) is explicitly in the policy's read or write roots. This
  makes a session/always prompt grant and `allow_read = ["~/.ssh"]` in
  `config.toml` both work. A grant elsewhere, such as a workspace or an
  unrelated folder, still does not open workspace `.env` or other secrets.
- Every other protected root remains `never_offered` (protected minus
  `~/.ssh`): no prompt, no session grant, no folder offer. The brokered
  config editor still refuses adding a grant that reaches `~/.ssh`
  (`reaches_protected`), so only the user's own config edit or the prompt
  opens it.

## Consequences

- `ssh` works after one prompt (once, session, or always) or one config line,
  and the model never needs the private key's contents.
- The user can still be socially engineered into approving `~/.ssh`; the panel
  names `~/.ssh` and the command, and the decision is journaled as an `access`
  row like any other prompt.
- Git/deck guards that call `permission::protected` still treat `~/.ssh` as
  protected storage.

## Evidence

- E2E: `cargo test -p construct-dev --test it permission::` covers the prompt
  for `~/.ssh` (file tool and blocked shell rerun), a session approval covering
  later ssh calls, the headless `allow_read = ["~/.ssh"]` path, and `.gnupg`
  remaining unoffered.
- Unit: `permission::grants`, `permission::paths`, and
  `sandbox::secret_files` cover folder offers, SSH normalization, and secret
  exemption.
