# 0086 — GitHub CLI credential broker and Deck-only `developer`

Status: accepted. 2026-12-12. Amends ADR 0016 and ADR 0030.

## Context

Issue [#496](https://github.com/strf0x1/construct/issues/496) showed a split between
how models naturally work with GitHub and what construct's sandbox allowed:

- Every session registered the `developer` tool (ADR 0030), adding schema bytes
  to `enable_tools` even though `developer` only covered writes (`issue_create`,
  `pr_create`, `commit`, `push`) and was built primarily for Deck VM guests that
  have no credentials at all.
- Models reached for ordinary `gh` (`gh issue view`, `gh run view --log-failed`),
  which failed inside Landlock/Seatbelt because `~/.config/gh` is out of reach
  and `GH_TOKEN` is scrubbed. Models fell back to unauthenticated `curl` and the
  learning pass recorded `gh` as broken.

Giving the sandboxed shell a blanket token is the wrong default: a shell reading
untrusted issue bodies or CI logs could exfiltrate the token into the transcript
or act on unrelated repositories. At the same time, users want different
optional protection levels while keeping out-of-the-box local ergonomics on par
with other harnesses.

## Decision

### 1. `[github]` protection levels and token sources

Construct adds a `[github]` configuration table (overridable for one run via
`CONSTRUCT_GITHUB_MODE`) with four explicit modes and an orthogonal token source:

- `mode = "broker"` (default): a host-side credential broker sits behind a `gh`
  shim on the sandbox's `PATH`. The token never enters the sandbox or context
  window. Reads run silently, writes prompt once (with `Once`, `Session`, and
  `Always` persisted to `[github] allow`), and dangerous operations (`repo
  delete`, `issue delete`, `release delete`, `pr merge --admin`, `gh api -X
  DELETE`, admin API mutations) ask every time (`Once` / `Deny` only).
- `mode = "read-only"`: brokered reads only; all writes and dangerous operations
  are refused without prompting.
- `mode = "direct"`: opt-in escape hatch injecting `GH_TOKEN` and an isolated
  `GH_CONFIG_DIR` inside `$TMPDIR` directly into the sandboxed shell for `gh`
  extensions or custom scripts, optionally paired with a fine-grained PAT.
- `mode = "off"`: no GitHub credentials reach the shell (also enforced
  automatically in Deck tasks when `DECK_GITHUB_URL` or `DECK_MANAGED` is set).

`token` defaults to `"gh"` (the host's `gh auth token` or host `GH_TOKEN`) and
can be set to `{ secret = "CONSTRUCT_GH_TOKEN" }` to resolve a fine-grained PAT
through secretspec. `repos` defaults to the checkout's GitHub remotes
snapshotted once from `.git/config` at session start (so editing `.git/config`
mid-session cannot widen scope); `"*"` allows any repository.

### 2. Broker mechanics

- **Shim & channel**: `construct` dispatches on `argv[0] == "gh"` when
  `CONSTRUCT_GH_BROKER` is set, symlinked at `$TMPDIR/gh-shims/gh` (with the
  binary's canonical path added to `Policy.system`). Each shell call binds its
  own `0600` Unix socket in `$TMPDIR`, allowing sequential and concurrent `gh`
  calls inside one `bash` invocation on both Linux (Landlock) and macOS
  (Seatbelt).
- **Untrusted workspace isolation**: file-reading flags (`--body-file`,
  `--input`, `-F k=@file`, `release upload`) and local git hints (branch name,
  `--fill` commit) are read inside the sandbox under Landlock/Seatbelt and sent
  over the socket. The host broker executes `gh` in a clean empty scratch
  directory with explicit `--repo`, staged copies of attached files, `GH_TOKEN`,
  and an isolated `GH_CONFIG_DIR`—never trusting `.git/config` or reading host
  paths named by the sandbox.
- **Refused subcommands and redaction**: `auth`, `config`, `alias`, `extension`,
  `secret`, `ssh-key`, and `gpg-key` are always refused. Both stdout and stderr
  are scrubbed through `guard::Redactor` (exact active token + token patterns)
  before crossing back into the sandbox.
- **Loopback Git Smart-HTTP proxy**: in `broker` and `read-only` modes, each
  shell call also binds a per-call loopback HTTP/1.1 listener
  (`http://127.0.0.1:<port>/p/<nonce>/`) and injects `GIT_CONFIG_COUNT` env
  vars rewriting GitHub HTTPS and SSH URLs (`https://github.com/`,
  `git@github.com:`, `ssh://git@github.com/`) to it. Real `git` runs entirely
  inside Landlock/Seatbelt (zero host `git` execution on `.git/config`, and
  `pre-push` hooks stay sandboxed without credentials). Only the four Smart-HTTP
  endpoints are routed (`info/refs` and `git-upload-pack` / `git-receive-pack`)
  for allowlisted repos. `git-upload-pack` reads run silently (with Basic auth
  when logged in, falling back to unauthenticated for public repos).
  `git-receive-pack` parses pkt-line ref updates before forwarding anything
  upstream, verifies fast-forward ancestry in a throwaway bare gitdir
  symlinking only `<workspace>/.git/objects` with an empty `config`, and gates
  pushes through `Perms` (fast-forward non-default branch pushes support
  `push:<owner/repo>` and branch-pattern grants like `push:feature/*`; default
  branch pushes, deletions, tag overwrites, and force pushes are `once_only`).
  In `direct` mode, `GIT_CONFIG_COUNT` wires a `$GH_TOKEN` credential helper.
- **Mid-command asks and background jobs**: interactive `bash` calls pause their
  timeout countdown while a `gh` or `git push` permission prompt is open.
  Background shell jobs (`background = true`) run both handles non-interactively
  (reads and pre-existing `[github] allow` grants only).
- **Scoped operation approvals**: `OperationAsk` gains optional `grant_key`,
  `persist`, and `once_only` fields. Exact-plan asks (Deck `developer`,
  `wake.persist`, `script.approve`) keep their existing behavior; brokered
  writes remember `gh:write:<owner/repo>` for `Session` or persist it to
  `[github] allow` on `Always`; `once_only` asks never offer or honor `Session`,
  `Always`, or Tier 2 auto-approval.

### 3. `developer` becomes strictly Deck-only

`DeckTools` now registers `developer` only when `DECK_GITHUB_URL` is set
(`deck.github.is_some()`), matching the boundary tools and `deck`. `worktree_note`
is gated on the same condition so local sessions are never pointed at a tool
they do not have. Plain local sessions drop `developer` from `enable_tools`.

## Consequences

- Local agents use ordinary `gh` out of the box with zero configuration once
  the developer has run `gh auth login`, while keeping tokens out of the sandbox
  and context window.
- Users can dial protection across `off` / `read-only` / `broker` / `direct` and
  layer a fine-grained PAT on top.
- `developer` remains focused on Deck VM tasks where the guest holds no
  credentials and Deck's gateway owns publishing; the overlapping local
  host-runner tests are retired.
- Plain local sessions shrink their first request by dropping `developer` from
  `enable_tools`.

## Evidence

- Issue [#496](https://github.com/strf0x1/construct/issues/496) (revised design
  comment and PR 1 implementation on `feat/496-gh-broker`).
- E2E coverage in `crates/construct-dev/tests/github_broker.rs`,
  `crates/construct-dev/tests/git_proxy.rs`, and
  `crates/construct-dev/tests/deck_github.rs`, plus unit tests in
  `crates/construct-core/src/config/github.rs`,
  `crates/construct-core/src/github/`, and
  `crates/construct-core/src/permission/operation.rs`.
- Golden request snapshots updated via `cargo run -q -p construct-dev -- snapshots`
  reflecting the removal of `developer` from plain local sessions.
