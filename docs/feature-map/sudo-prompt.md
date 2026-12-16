---
id: sudo-prompt
status: verified
surfaces: [tui]
depends: [crates/construct-core/src/sudo, crates/construct-core/src/permission, crates/construct-core/src/tools/builtin/shell/github_env.rs, crates/construct-tui/src/overlays/ask, crates/construct-dev/tests/sudo_broker.rs]
verified_at: de4f3d99db07f1dbb1eb1b752fa5d7609016c20b
verified_deps: 26308fb70dc9cdd0
---
# Sudo password dialog

When a shell command invokes `sudo` during an interactive TUI session, the sandboxed `sudo` shim forwards `(argv, cwd, stdin)` over a per-call Unix socket to a host broker, pauses the shell call's timeout, and pops a bounded `SUDO` panel at the bottom of the screen without clearing the transcript above. The panel displays the target user (default `root`, or `-u`), canonical `cwd`, and the full anti-spoofing-sanitized command inside a scrollable viewport (showing `rows A–B/N · ↑/↓ to scroll` when long; never silently truncating with `...`), plus a masked `Password: ••••••` input row pinned at the bottom. Submitting runs `/usr/bin/sudo -S -k -p <sentinel> [flags] -- <command>` directly via `execve`, strips the sentinel, retries wrong passwords with `"Incorrect password — try again"` up to 3 attempts, scrubs all attempted passwords (even `< 8` chars) before output returns, and never persists passwords anywhere.

## Sub-features

- `sudo-prompt-panel` bounded `SUDO` overlay preserves transcript context above, shows user, `cwd`, and full `argv`.
- `sudo-prompt-scroll` long commands show `rows A–B/N · ↑/↓ to scroll` and scroll via `up`/`down`/`pgup`/`pgdn`/`home`/`end` while keeping the password row pinned.
- `sudo-prompt-sanitize` ANSI control sequences, `\r`, `\n`, and bidi/hidden Unicode characters are escaped visibly.
- `sudo-prompt-masked` typed characters render as `••••••`, never plaintext, and are zeroized in RAM on submit, deny, or drop.
- `sudo-prompt-retry` wrong passwords reopen the modal with `"Incorrect password — try again"` up to 3 attempts without leaking raw sudo prompts to the model.
- `sudo-prompt-deny` `Esc` denies the single `sudo` invocation without cancelling the turn.
- `sudo-prompt-guardrails` every invocation passes `-k`, short passwords (`< 8` chars) are scrubbed from output, and headless/ACP runs plus `-i`/`-s`/`-b`/`-v`/`-e`/`sudoedit` fail cleanly without hanging.

## How to get to it (user POV)

- Ask construct to run a `sudo` command in an interactive TUI session; the `SUDO` panel appears automatically at the bottom of the screen.
- Inspect the command (`up`/`down`/`pgup`/`pgdn`/`home`/`end`), type the password, press `enter` to authenticate or `esc` to deny (`ctrl+c` cancels the turn).

## Done when

- The `SUDO` panel renders over the bottom area without clearing the transcript above it, displaying target user, `cwd`, full scrollable `argv`, and `Password: ••••`.
- A mistyped password reopens the modal with `Incorrect password — try again (attempt 2/3)`.
- Entering the right password executes the command with `-S -k`, scrubs even `< 8`-char passwords to `[REDACTED:SUDO_PASSWORD]`, records a password-free `operation` row in `journal.sqlite`, and never writes passwords to requests, journal, config, or history.

## Driving it

Preconditions:

- Baseline state; `setup.sh` installs a fake host sudo (`{outside}/fake-sudo`) expecting password `pw42` and verifying `-S -k -u www-data`. Recipe: `.agents/skills/verify-construct/recipes/sudo-prompt`.

- **Trigger & Scroll.** Ask for a long `sudo -u www-data` command. Drive: `type run sudo verification`, `key enter`, `wait "SUDO" 8000`, `sleep 600`, `key end`, `sleep 150`. Expect: transcript visible above, `SUDO` badge (`fg=#1a1b26 bold`), `www-data`, `rows 1–` and `↑/↓ to scroll`, and `FINAL_TAIL_TOKEN` after scrolling.
- **Mask & Retry.** Enter a wrong password. Drive: `type bad1`, `sleep 150`, `expect "Password: ••••"`, `key enter`, `wait "Incorrect password — try again" 6000`, `sleep 600`. Expect: masked bullets (`••••`) and retry notice with `attempt 2/3`.
- **Authenticate.** Enter the valid 4-char password. Drive: `type pw42`, `sleep 150`, `expect "Password: ••••"`, `key enter`, `wait "all sudo verified" 6000`, `gone "⚠ SUDO" 1000`. Expect: the panel closes and the turn finishes.
- **Second view.** The recipe's `check.sh`. Drive: `.agents/skills/verify-construct/scripts/drive.sh .agents/skills/verify-construct/recipes/sudo-prompt`. Expect: `ok: sudo ran with -S -k, scrubbed short password, retried wrong password, and logged password-free audit row` — last request has `sudo-verified user=www-data` and `[REDACTED:SUDO_PASSWORD]` with no leaked password or sentinel, `journal.txt` records `operation` `sudo` `once`, and `sudo.log` confirms `HAS_S=yes HAS_K=yes`.

## Gotchas

- Keys pressed during the first 450 ms after the modal opens are ignored; always `sleep 600` after `wait "SUDO"` and after `wait "Incorrect password — try again"`.
- The border breathes between two ambers, so `settle` never returns while open; use `wait` and `sleep`.
- `sudo-prompt-sanitize`, `sudo-prompt-deny`, and `sudo-prompt-guardrails` (headless, rejected flags, 3-attempt failure, `PauseableTimer`) are also covered by `cargo test -p construct-dev --test it sudo_broker::`.
