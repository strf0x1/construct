---
title: Troubleshooting
---

# Troubleshooting

Start in the directory where the problem happened. Run `construct --version` and `construct config` to check which binary and settings you’re using.

| Symptom | First check |
| --- | --- |
| Shell can’t find construct | [Check your install directory](install.md#check-the-installation). |
| A local model forgets, repeats itself or writes half a file | Run `construct doctor --model NAME/ID` ([what it checks](providers.md#check-how-a-model-works-with-tools)). |
| Chat works but tools fail | Run `construct providers test NAME` with your [provider name](providers.md). |
| A command works interactively but fails in a script | Check for [headless permission denials](#headless-permission-denials). |
| A remote task stops making progress | Run `construct hub status` and look for an offline peer or an open [permission question](peers/index.md). |

## Where state lives

| Path | Contents |
| --- | --- |
| `$CONSTRUCT_HOME/config.toml` | Configuration. `$CONSTRUCT_HOME` defaults to `~/.construct`. |
| `$CONSTRUCT_HOME/projects/<id>/journal.sqlite` | Every event of every session run in that project. |
| `$CONSTRUCT_HOME/projects/<id>/NOTES.md` | Notes construct learned about the project. |
| `$CONSTRUCT_HOME/jev.log` | One JSON line per classifier call. |
| `$CONSTRUCT_HOME/learn.log` | The learning pass's own record. |
| `$CONSTRUCT_HOME/spill/` | Tool output too large for the context. |
| `$CONSTRUCT_HOME/peer.stopped` | Why a peer last exited with code 77. |

```sh
construct config
```

`construct config` prints the config path, the effective settings, and one provenance line per value. A value shown as coming from `env` or `stamp` is not in the file, which is the usual reason editing `config.toml` changed nothing.

## Sessions and journal queries

`/status` in the TUI shows the current session id. From a shell:

```sh
construct sessions show <id>
construct sessions export <id>
```

`sessions show` prints a readable transcript and searches every project's journal for the id. `sessions export` prints JSONL in the old `sessions/<id>.jsonl` shape and reads the current directory's project journal, so run it from that project. If it says `no session <id> in this project's journal`, the session belongs to another project; `sessions show` can still find it.

There is no `construct journal query` subcommand. The agent queries its own journal with the read-only `journal_query` tool, after enabling it with `enable_tools`. For a direct look, use SQLite:

```sh
ls ~/.construct/projects
sqlite3 ~/.construct/projects/<id>/journal.sqlite \
  "select type, count(*) from events group by type order by 2 desc;"
```

The table is `events(seq, session_id, type, v, at_ms, payload)`, and the payload is JSON. A session is the rows sharing a `session_id`; its first row is the `head` event.

## Model and provider errors

Run the offline listing first:

```sh
construct providers
construct providers test <name>
```

`providers` shows each provider's URL, dialect, key name, whether that key is set, and the last failed fetch. `providers test` separates a model-list failure from a reply failure from a tool-call failure, with a time for each.

Common messages:

- `no provider "x"; there are: ...` means the first segment of the selector is not a configured provider. Add the table, or use a bare model id.
- An ambiguous bare id is refused with the candidate providers listed. Qualify it as `provider/id`.
- `no API key: OPENAI_API_KEY or OPENROUTER_API_KEY` means no key resolved for the default endpoint. Run `construct secrets set`, or set `api_key_secret = ""` for a keyless endpoint. A named provider names its own secret, usually `<NAME>_API_KEY`.

### A 400 that will not go away

construct treats an HTTP 400 that names one of the optional wire fields `prompt_cache_key`, `min_p`, or `presence_penalty` as a capability problem: it drops that field and retries once, and keeps it off for the rest of the process. A 400 naming a reasoning-effort field is retried once without the effort setting. Core fields such as `max_tokens` and `temperature` are not dropped.

A 400 that names no optional field is a real request error. Check the model id, `base_url` (it should end at `/v1`), and any `max_tokens` or provider dialect setting. `construct providers test <name> --model <id>` sends a short request and shows the full error.

### Context overflow

When history exceeds the window, construct stubs old tool results first and then summarizes older rounds. If the provider still reports an overflow, the error names the limit. `/status` shows which source set the window. Set one explicitly:

```toml
[providers.local]
base_url = "http://127.0.0.1:8080/v1"
context_window = 32768
```

A window stated in the overflow error wins for that session. A local server that does not state a window otherwise falls back to the top-level `context_window`, which defaults to `131072` and can be far too large for a small model.

### TLS: no CA certificates found

On a host with no trust store, the client fails with:

```
no CA certificates found: set SSL_CERT_FILE=/path/to/ca-certificates.crt (or CONSTRUCT_CA_FILE), or install ca-certificates
```

Set `SSL_CERT_FILE` to a PEM bundle, or `CONSTRUCT_CA_FILE` to a PEM bundle or one DER certificate. `CONSTRUCT_CA_FILE` adds roots without changing the system store. Static musl builds also carry Mozilla's roots, so they work with no certificate store on the host.

## Sandbox errors

On Linux, a kernel older than 5.13 has no Landlock. The shell helper fails with:

```
Landlock isn't available on this kernel, so commands can't be sandboxed. Set [sandbox] mode = "off" in config.toml to run without it.
```

The binary still runs; only sandboxed shell calls fail. Upgrading the kernel is the real fix. Setting `[sandbox] mode = "off"` removes the filesystem boundary and is not recommended.

On macOS, a Seatbelt denial reads `Operation not permitted` where Linux says `Permission denied`. The default policy allows the workspace, a private temp directory, system paths, and toolchains, and nothing else under `$HOME`. A path outside that set needs an entry under `[sandbox] allow_read` or `allow_write` in `$CONSTRUCT_HOME/config.toml`.

## macOS Gatekeeper

A binary downloaded through a browser is quarantined and macOS refuses to run it. The installer's `curl` download is not quarantined. To clear a browser download:

```sh
xattr -d com.apple.quarantine construct
```

A stamped peer is not notarized either. The stamp appended by `construct build` breaks `codesign --strict`, although the binary still runs.

## Headless permission denials

`construct run`, `construct watch`, and `construct peer` cannot show a prompt. An action that would ask is denied, and the tool result says so:

```
[permissions: not run. Flagged as gray (...); cannot prompt in a headless run.
To allow explicitly, add a shell rule to [permissions] allow in config.toml.]
```

Options: run the same prompt in the TUI and approve the action once; use `construct run --mode auto "..."`, which allows benign reads outside the workspace but still gates risky commands and writes; or add a narrow rule to `$CONSTRUCT_HOME/config.toml`:

```toml
[permissions]
allow = ["shell:cargo test*", "read:~/src/shared/**"]
```

Protected host roots and workspace secret files are never auto-allowed by a rule. A rule that names one is not a way around the boundary.

## Classifier records

The Tier 2 classifier is off by default. `shadow` logs verdicts without changing decisions; `enforce` runs only on gray-zone calls and fails closed. Both write JSON lines to `$CONSTRUCT_HOME/jev.log`:

```sh
tail -n 20 ~/.construct/jev.log
```

A missing key, a timeout, or an HTTP error in `enforce` mode produces a denial or a prompt, never an allow.

## Where to file issues

Report a bug at <https://github.com/strf0x1/construct/issues>. Include `construct --version`, `uname -sm`, the relevant part of `construct config`, and the session id from `/status`. Do not paste a secret; `construct secrets status` shows which names resolve without printing values.
