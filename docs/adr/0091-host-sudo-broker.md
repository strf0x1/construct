# 0091 — Host-side `sudo` broker and masked TUI password dialog

Status: accepted. 2026-12-14. Builds on ADR 0086.

## Context

Issue [#519](https://github.com/strf0x1/construct/issues/519) identified a gap
when using construct for real machine administration (installing packages,
managing system services, inspecting root-owned state): running `sudo` inside
the sandboxed shell always fails because Linux Landlock sets
`PR_SET_NO_NEW_PRIVS` (`sandbox/landlock.rs`), macOS Seatbelt denies privilege
elevation (`sandbox/seatbelt.rs`), and shell calls run with `stdin =
Stdio::null()`.

Weakening the sandbox or storing the user's `sudo` password in `secretspec`,
the OS keyring, or environment variables would violate construct's credential
boundary: any stored or cached privilege credential risks leaking to the model,
shell history, process listings, or subsequent unapproved commands.

## Decision

### 1. Host-side broker over a per-call Unix socket

Reuse the per-call broker pattern from ADR 0086 (`github/broker.rs`,
`shell/github_env.rs`, `PauseableTimer`):

- **Shim & channel**: `construct` dispatches on `argv[0] == "sudo"` or
  `"sudoedit"` when `CONSTRUCT_SUDO_BROKER` is set, symlinked at
  `$TMPDIR/sudo-shims/{sudo,sudoedit}` (with the binary's canonical path added
  to `Policy.system`). Every shell call binds a per-call `0600` Unix socket in
  `$TMPDIR` and prepends `sudo-shims` alongside `gh-shims` on `PATH`.
- **Interactive TUI only (v1)**: `Ask` gains `ask_secret(&self, SudoAsk) ->
  SecretReply` and `supports_secret(&self) -> bool` (defaulting to `false` /
  `SecretReply::Unsupported`). Only `TuiAsk` overrides it. Headless runs
  (`NoAsk`), background jobs, wakes, and ACP/remote peers (`ClientAsk`) refuse
  `sudo` immediately with a clear error rather than hanging.
- **Rejected flags**: Before prompting, the host broker parses `argv` and
  rejects interactive, background, caching, or prompt-overriding flags (`-i` /
  `--login`, `-s` / `--shell`, `-b` / `--background`, `-v` / `--validate`,
  `-e` / `--edit` / `sudoedit`, `-A` / `--askpass`, `-p` / `--prompt`, `-n` /
  `--non-interactive`, `-K` / `--remove-timestamp`, and unknown options before
  `--`), as well as empty commands. Only safe pass-through flags (`-u` /
  `--user`, `-g` / `--group`, `-H` / `--set-home`, `-E` / `--preserve-env`,
  `-P` / `--preserve-groups`, `-k`, `-S`) are forwarded before `--`.

### 2. Security and privacy invariants

- **Never stored**: Passwords live in `zeroize::Zeroizing<String>` in RAM only
  and are never written to `secretspec`, OS keyring, config files, disk,
  `Event` payloads, or `journal.sqlite`. `SecretReply` does not implement
  `Serialize` and redacts itself in `Debug`.
- **No shell history or cmdline exposure**: The host broker spawns
  `/usr/bin/sudo` (overridable in tests via `CONSTRUCT_SUDO_BIN`, rejected if
  inside sandbox-writable roots) directly via `execve`
  (`tokio::process::Command::new`, never a shell wrapper) with
  `stdin(Stdio::piped())`, `SUDO_ASKPASS` and `CONSTRUCT_SUDO_BROKER` removed.
  The password plus `\n` (and any captured piped stdin) is written once to the
  private pipe FD, the write FD is closed immediately, and the buffer is
  zeroized.
- **Always `-k` (no silent ticket reuse)**: Every invocation passes `-S -k -p
  <internal-sentinel> [safe-flags] -- <command...>` so every `sudo` call
  prompts with the exact command and password; a second `sudo` call can never
  ride silently on a cached timestamp ticket.
- **Transient exact-string output redaction**: All attempted passwords for the
  call (even `< 8` characters, bypassing `guard/vault.rs`'s 8-char floor) are
  scrubbed from stdout and stderr as `[REDACTED:SUDO_PASSWORD]` before bytes
  cross back into the sandbox, alongside standard `guard::Redactor` pattern
  scrubbing, and then zeroized on drop.
- **Sentinel stripping & wrong-password retry**: `<internal-sentinel>` is
  stripped from stderr before forwarding so the model never sees raw sudo
  prompts. Auth failure (re-prompt sentinel count >= 2, or non-zero exit with
  sudo's retry/incorrect-password diagnostic after prompting) re-opens the TUI
  modal with `"Incorrect password — try again"` up to 3 attempts while pausing
  the shell call's `PauseableTimer`, then fails cleanly without leaking raw
  prompts or passwords.

### 3. Bounded, scrollable, anti-spoofing TUI dialog

`Request::Sudo(SudoAsk)` renders inside `construct-tui`'s bottom permission
panel (`overlays/ask/sudo.rs`) without clearing the transcript above it:

- Displays target user (and group if given), canonical `cwd`, and the full
  unambiguous `argv`, wrapped cleanly in a scrollable viewport (capped so
  surrounding conversation context stays visible and the password row stays
  pinned at every terminal size). When content exceeds the viewport, an
  explicit `rows A–B/N · ↑/↓ to scroll` indicator is shown; text is never
  silently cut off with unscrollable `...`.
- Escapes all control sequences (ANSI ESC, `\r`, `\n`, `\t`, C0/C1) and
  hidden/bidi Unicode characters (RLO/LRO/isolates, zero-width spaces, BOM,
  Unicode tag characters) so arguments cannot overwrite or hide parts of
  themselves.
- Renders masked input (`••••••`), `Enter` to authenticate, `Esc` to deny this
  invocation without cancelling the turn, and `Ctrl+C` to cancel the turn.

## Consequences

- Interactive TUI sessions can run privileged commands when explicitly
  authenticated by the user without loosening Landlock/Seatbelt or persisting
  credentials.
- Every `sudo` invocation costs an explicit password entry (`-k`) by design;
  convenience caching is intentionally ruled out in v1.
- Remote peer / ACP `sudo` remains refused until a dedicated secret-input
  extension is specified in `strf0x1/sprawlcommons-acp`; peer sessions are
  covered by ADR 0096's dedicated construct-to-construct secret channel,
  leaving `construct acp`/Deck without a secret path.

## Evidence

- Issue [#519](https://github.com/strf0x1/construct/issues/519).
- Unit tests in `crates/construct-core/src/sudo/` and
  `crates/construct-tui/src/overlays/ask/sudo.rs`.
- E2E coverage in `crates/construct-dev/tests/sudo_broker.rs` and TUI drive
  recipe `.agents/skills/verify-construct/recipes/sudo-prompt`.
