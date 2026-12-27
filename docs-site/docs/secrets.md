---
title: Secrets
---

# Secrets

If a provider asks for a key, enter it at the keyring prompt. Keep it out of chat, shell history and project files.

```sh
construct secrets set OPENROUTER_API_KEY
construct secrets status
```

Look for the key’s name and status. If the provider still uses an old key, check whether your shell has an environment override. Redaction can miss secrets, so avoid asking the agent to print credentials.

## Where a secret comes from

A secret is resolved by name. The environment is checked first, then the OS keyring; a miss is cached for the process. Store a value in the keyring with:

```sh
construct secrets set OPENROUTER_API_KEY
```

With no value argument, the command reads one line from stdin after printing the name, so the value does not appear in your shell history or process list. It prints `stored OPENROUTER_API_KEY in the keyring`. Re-running `set` for the same name replaces the stored value.

```sh
construct secrets status
```

`status` prints one line per known name and its source. It never prints a value:

```
✓ OPENROUTER_API_KEY
· EXA_API_KEY
```

`✓` means the name resolves; `·` means it does not. A build without the `keyring` feature, which includes the `lean` bundle, has no credential store: `set` refuses and says to export the value in the environment instead. A Deck-managed guest also refuses, because the host owns its credentials.

The known names are `OPENAI_API_KEY`, `OPENROUTER_API_KEY`, `TYPESAFE_API_KEY`, `EXA_API_KEY`, `BRAVE_API_KEY`, and `TAVILY_API_KEY`. A provider that declares another name, such as `GPUBOX_API_KEY`, resolves that name the same way.

## What tools never inherit

Every sandboxed shell command and MCP server starts with a reduced environment. construct removes a variable when any of these holds:

- Its name says it is a credential: `API_KEY`, `GH_TOKEN`, `PGPASSWORD`, `BASIC_AUTH`. Names that only contain such a word, such as `KEYBOARD_LAYOUT`, `GIT_AUTHOR_NAME` or `MAX_TOKENS=4096`, pass.
- Its value is a credential whatever the name: a known key format, a JWT, a private key, a URL with a password in it (`DATABASE_URL=postgres://app:…@db/app`), or a secret construct has already resolved. `HTTP_PROXY`, `HTTPS_PROXY` and other `*_PROXY` variables skip this check, because without them commands could not reach the network.
- Its name is one of construct's known secrets.

So a CI token or deploy key nobody declared is still kept from tools. The check can't recognise every credential: a random value under an ordinary name passes.

`construct config` lists the names withheld in your shell. When a command expands one, its result says the variable was withheld rather than unset.

### Letting a variable through

To give shell commands a variable that is withheld, name it exactly:

```toml
[sandbox]
allow_env = ["NPM_TOKEN"]
```

It takes effect in the next session. Commands, and anything they run, can then read the value and send it anywhere they can connect. The model still sees it redacted. An agent can propose the change, and you are asked before it is written. MCP servers don't get these variables; they get the `secrets` their own table names.

`SSH_AUTH_SOCK` is always removed and can't be listed. An agent holding the user's ssh agent could push anywhere the user can. Deck's control-gateway variables are the same.

## Protected places

These paths under `$HOME` are never auto-approved and never opened by a permission rule:

- `~/.ssh`
- `~/.gnupg`
- `~/.aws`
- `~/.kube`
- `~/.docker/config.json`
- `~/.config/gh`
- `~/.netrc`
- `~/.npmrc`
- `~/.pypirc`
- `~/.git-credentials`

construct's own home (`$CONSTRUCT_HOME`, default `~/.construct`) is protected the same way, as are the benchmark key files. The tools reach construct's config, journals, memory, and skills through construct itself, not through a shell command.

`~/.ssh` is the exception a prompt may offer: when `ssh` is blocked reading its config, `known_hosts` or a key, the permission panel asks about the `~/.ssh` folder once. Approving it for the session or always lets `ssh` read its keys so it can connect; the redactor still covers tool output and journal rows. Adding `~/.ssh` to `[sandbox] allow_read` in `$CONSTRUCT_HOME/config.toml` grants the same access without a prompt.

Every other protected place is never offered in a permission prompt, and a folder containing one cannot be approved as a folder: the only way in is an explicit path written in `$CONSTRUCT_HOME/config.toml`, for example under `[sandbox] allow_read`. A session grant cannot open one of those paths.

## Workspace secret files

File tools refuse `.env`, `.env.*`, private keys (`*.pem`, `*.key`, `*.p12`, `*.pfx`), `id_rsa*`, `id_ed25519*`, `*credentials*.json`, and `*secret*.{yml,yaml,json,toml}`. `.env.example`, `.env.sample`, `.env.template`, and `.env.dist` are exempt because they hold templates, not live values.

For a denied `.env*` file inside an allowed read root, `read` returns the keys-only view below instead of failing. A notice says values and comments are redacted, then each variable is listed:

```
DATABASE_URL=<redacted>
STRIPE_KEY=<redacted>
```

ADR 0083 describes the same view as `KEY=[REDACTED]`; the tool's actual marker is `<redacted>`. Comments and multiline values are dropped, and the file is not marked as read.

The sandbox deny list can be extended in `$CONSTRUCT_HOME/config.toml`:

```toml
[sandbox]
deny_read = ["config/prod-*.json", "!config/prod-example.json"]
```

A leading `!` negates an earlier match; the last matching rule wins.

## Redaction of output

Tool output, live shell output, spill files, background job results, and journal rows pass through a redactor before reaching the model. It replaces two kinds of text:

- Exact values: every non-empty value loaded from workspace `.env*` files and every secret resolved in the process, in raw, base64, and URL-encoded forms. A hit becomes `[REDACTED:<VAR>]`.
- Patterns: API keys, AWS access keys, JWTs, private key blocks, and `name=value` or `name: value` assignments whose name ends in `password`, `secret`, `token`, `api_key`, `access_key`, or `private_key`. These become `[REDACTED]`, `[REDACTED:API_KEY]`, or `[REDACTED:PRIVATE_KEY]` depending on the match.

The redactor is conservative around source code: a type expression such as `Option<String>`, a bare `String`, and a config line such as `api_key_secret = "OPENAI_API_KEY"` are left alone. A value already written as a placeholder is not redacted again.

The learning stores use the same detectors before they keep anything. Text that contains a credential is refused, and so is text that tries to steer future prompts.

## MCP servers and peers

An MCP server gets only the secrets its own table names:

```toml
[mcp.docs]
command = "npx"
args = ["-y", "@example/docs-mcp"]
secrets = ["DOCS_API_KEY"]
```

Only `DOCS_API_KEY` is added to that server's environment, and only if it resolves. A named secret that is not set is left out, so an optional key does not stop a server from starting. The rest of the environment is the scrubbed one above.

A stamped peer with `llm = "hub"` holds no model key. Its model calls go through a loopback gateway on the peer to the hub; the hub resolves the provider and takes the key from its own environment or keyring. The gateway's bearer token exists only in the peer process, and sandboxed tools get a credential-free environment, so a shell command on the peer cannot spend the hub's key through the local port. Revoking a peer ends its link and its in-flight model calls at once. See [Hub and peers](peers/index.md) and [A real deployment](peers/walkthrough.md).
