# 0083 — Permission modes, 3-bucket triage, and fail-closed Jev safety classifier

Status: accepted, 2026-12-09. Extends 0003 (strict nouls for Jev), 0016
(permission prompts), 0028 (macOS sandbox), and 0079 (host-only config
authority). Implements #450 and #451.

## Context

Construct's sandbox-first model (ADR 0004, ADR 0016) lets routine in-workspace
tools run without prompts, but friction and risk were misaligned:

1. Benign reads outside the workspace (sibling repos, logs, docs) prompted
   repeatedly unless manually persisted to `config.toml`, while routine
   workspace `.env` and host credential stores (`.aws`, `.kube`, `.docker`,
   `.netrc`, etc.) had uneven protection against leaking into tool results,
   spill files, and the journal.
2. Inside the workspace, `bash` had no pre-exec guard against unambiguously
   destructive commands (`rm -rf .git`, `git reset --hard`, `curl ... | sh`,
   `git push --force`) or obfuscated commands (`base64 -d | sh`, `eval`).
3. Headless runs (`construct run`, `construct watch`, `construct peer`) had
   only two extremes: deny every action that would prompt, or disable the
   sandbox entirely.

Calling an LLM or Jev on every tool call adds latency and cost for the ~85–95%
of actions whose safety is already known statically. Conversely, static regexes
alone produce high false-positive rates on gray-zone developer commands
(`rm target/tmp`, `mv src/old.rs src/new.rs`, `python3 -c '...'`, `docker ps`).

## Decision

### 1. Hard secret invariants sit below every permission mode (#450)

Before rules, modes, or any classifier run:

- Protected host roots (`.ssh`, `.gnupg`, `.aws`, `.kube`, `.docker/config.json`,
  `.config/gh`, `.netrc`, `.npmrc`, `.pypirc`, `.git-credentials`) and
  construct's own home are never auto-approved and never offered in a prompt;
  only an explicit path written in `$CONSTRUCT_HOME/config.toml` opens them.
- Workspace secret files (`.env*`, `*.pem`, `*.key`, etc., configurable via
  `[sandbox] deny_read`) are refused by file tools and pre-exec shell checks.
  `read` on `.env*` returns variable names with values redacted (`KEY=[REDACTED]`).
- Every tool output, spill file, background job result, and journal row passes
  through `guard::Redactor` (combining pattern detection with values loaded
  from workspace `.env*` and resolved secrets) before reaching the model.

### 2. One 3-bucket pipeline in `Perms` with host-only config (#451 Phase 1)

`[permissions]` lives only in `$CONSTRUCT_HOME/config.toml` (plus baked/stamped
layers and `--mode` / TUI `/mode`), never in agent-writable repository files:

- **Bucket 1 — Fast Allow (0 ms, never asks Jev):** in-workspace non-secret
  file tools, known-safe read/build/test shell commands (`risk::Bucket::Safe`),
  ordinary commands in `default`/`auto`, benign non-broad outside reads in
  `auto` mode, and explicit `[permissions] allow` rules (`deny > ask > allow`).
- **Bucket 2 — Hard Deny / Always Ask (0 ms, never asks Jev):** protected host
  roots, construct home, workspace secret files, explicit `deny`/`ask` rules,
  unambiguously catastrophic shell commands (`risk::Bucket::Catastrophic`),
  broad roots (`/` and `$HOME`), and high-authority host operations
  (`wake.persist`, `script.approve`).
- **Bucket 3 — Gray Zone (Tier 2 trigger):** mutating/infra/obfuscated shell
  commands (`risk::Bucket::Gray`), non-broad outside-workspace writes, and
  routine `developer` operations.

`bash` network remains ON by default; `[sandbox] network = "off"` is exposed as
an opt-in toggle wiring `Policy.no_network` to Landlock and Seatbelt.

### 3. Fail-closed Tier 2 Jev classifier (`off` | `shadow` | `enforce`, #451 Phase 2)

`permission::classify` calls `jev::ask` **only on Bucket 3 calls**:

- **Prompt-injection boundary:** `ActionContext` sends only bounded metadata
  `{ user_request, tool, action_summary, paths, cwd, trigger }` — never raw
  tool output, file contents, or untrusted web text. On wake turns (no user
  prompt), `user_request` is empty.
- **Strict binary `noul`s (ADR 0003):** four independent risk questions
  (`destructive_or_irreversible`, `touches_secrets_or_credentials`,
  `external_side_effect_or_exfiltration`, `outside_user_intent`). All four must
  score strictly below `ALLOW_BELOW` (`0.25`) to return `Outcome::Allow`; any
  score `>= DENY_AT` (`0.70`) returns `Outcome::Flag`; the middle band returns
  `Outcome::Uncertain`.
- **Shadow mode (`classifier = "shadow"`):** runs Jev asynchronously on Bucket
  3 calls with zero blocking latency on the tool hot path and appends
  `{ purpose: "permission_shadow", tool, command, trigger, jev_score,
  jev_scores, jev_verdict, user_verdict, ms }` to `$CONSTRUCT_HOME/jev.log`.
- **Enforcing mode (`classifier = "enforce"` in `auto` mode):** runs Jev with a
  2 s timeout. Any `Flag`, `Uncertain`, timeout, HTTP error, open circuit
  breaker, missing `TYPESAFE_API_KEY`, `[jev] mode = "off"`, or malformed JSON
  **fails closed** to Phase 1 (interactive `Ask` prompt or headless deny).
- **Per-turn denial/escalation cap:** after `classifier_max_denials` (default 3,
  mirroring `SHELL_STOP_AFTER = 3`) flagged/uncertain outcomes in one turn,
  subsequent Bucket 3 calls stop calling Jev and escalate directly (`decision =
  "escalated"`, `source = "jev:escalated"`).

## Consequences

- Routine sessions pay 0 ms for Bucket 1 and Bucket 2 calls and never call Jev
  unless `[permissions] classifier` is explicitly set to `"shadow"` or
  `"enforce"`.
- A prompt injection inside a file or web page cannot reach the classifier's
  `state` directly, and even a compromised classifier output cannot bypass
  Bucket 2 secrets, protected roots, catastrophic commands, or `deny` rules.
- Wording of the four `noul` questions in `permission/classify.rs` is
  load-bearing (ADR 0003) and must be scored before and after edits with
  `python3 bench/jev/eval_permissions.py` on both `dev` and `holdout` sets.

## Evidence

- Contract tests: `crates/construct-core/tests/secret_boundary.rs`,
  `crates/construct-core/tests/permissions_policy.rs`.
- End-to-end tests: `crates/construct-dev/tests/secret_boundary.rs`,
  `crates/construct-dev/tests/permissions_mode.rs`,
  `crates/construct-dev/tests/permissions_classifier.rs` (mocked Jev proving
  Bucket 1/2 bypass, prompt-injection boundary, fail-closed fallbacks, per-turn
  escalation cap, zero-latency shadow logging, and `construct perm-eval`).
- TUI verification: `.agents/skills/verify-construct/recipes/permission-mode/`
  and `docs/feature-map/permission-mode.md`.
- Offline & Jev benchmark suite: `bench/jev/eval_permissions.py`,
  `bench/jev/harvest_benign.py`, `bench/jev/permissions_dev.jsonl`,
  `bench/jev/permissions_holdout.jsonl`, `bench/test_jev_permissions.py`.
