# 0102 — construct documents itself to its agent, and settings get a project layer

Status: proposed. 2026-12-20. Amends ADR 0098 (the prompt line, the panel,
the locked list). Builds on ADR 0005, 0031, 0079, 0081, 0083 and 0100.

## Context

ADR 0098 lets the agent edit `config.toml`, and construct brokers the edit:
inert keys apply, grants ask with a TOML diff, locked keys are refused. That
fixed *writing* settings. It did not fix *knowing* them. The prompt says only
where the file is ("no list of keys: the tool results teach that"), so the
model learns a key exists only by guessing it and reading the refusal. When
asked to "add the cua-driver MCP server", a model has never seen construct:
it does not know `[mcp.<name>]` takes `allow_read`, `network` or `secrets`,
and it cannot look it up, because construct is too new to be in its training
data or reliably on the web. It searches the disk for construct's source or
gives up. The same gap holds for tool and wake scripts (ADR 0079): the model
has to guess the `ctx` API before `script propose` tells it what was wrong.

Hand-written agent docs would fix this for a month. construct changes weekly,
and a doc that lists keys or tool names drifts the first time someone adds
one without editing it. The fix has to make the reference come from the
code, and make the prose that can't be generated fail a gate when the code
it describes changes.

Two more gaps came up while designing this:

1. **Locked loosening pushes users to the bigger hammer.** ADR 0098 locks
   `[sandbox] mode`, `fallback`, `network` and the removal of deny rules.
   A user who wants one of these and finds the agent refused will edit the
   file by hand, and the easy edit is `mode = "off"`. A single question
   that shows exactly what changes is safer than that.
2. **A diff shows lines, not effects.** `allow_write = ["~"]` reads as small.
   On macOS `/tmp` is `/private/tmp`. An environment variable can override
   the key so the change does nothing. The panel should say what will
   happen, and that statement must come from construct, not from the model.

Settings are global only today: baked, stamped, `config.toml`, environment
(ADR 0050). Users want some of them per project, and the agent has to know
which file it is changing.

## Decision

### 1. A reference generated from the running binary

- `construct docs [topic]` prints a reference built from the binary that is
  running, so it describes exactly the installed version:
  - **settings:** every key path the `Config` derive deserializes, with its
    type, default (from `Config::default()`), its `///` doc, its class by
    direction from `config::class` (so the agent knows before it edits
    whether a change applies, asks or is refused), which files may set it,
    and its current value with the layer that set it (`Config.provenance`);
  - **tools:** the tools and groups in this build and config, as
    `construct manifest` sees them;
  - **scripts:** the `ctx` API a tool or wake script gets, with every
    reachable tool's input schema rendered as TypeScript declarations;
  - **MCP:** the `[mcp.<name>]` fields and what each opens.
- The source of a key's doc is the field's `///` comment. How the comment
  reaches the binary is up to the implementing PR, per convention 8: a
  derive that reads doc comments, or an xtask that extracts them into a
  checked-in table that the `docs` gate keeps current.
- **Gate:** the test that walks every key path for a class
  (`every_config_key_has_a_class`) also fails on a key with no doc. A new
  setting breaks CI until it is classified and documented.
- The docs-site configuration reference is the same output, checked by the
  `docs` gate, so the user-facing page cannot drift either.

### 2. A built-in `construct` skill carries the reference and the guides

- The skill is compiled into the binary: a third source beside the global
  library and the project kit. `skill_manage` refuses the name `construct`,
  and the learning pass never patches it.
- It costs one line in the skill index (ADR 0005, 0081). Nothing else joins
  the first request. ADR 0098's settings line stays one line, and inside a
  project it also names the project file (section 5).
- `SKILL.md` says in a few lines what construct is, which two settings files
  exist and which one wins, how an edit is brokered, and lists the guides.
  `skill` with `file: reference/<topic>` returns section 1's output, made
  when the file is viewed.
- **Guides** are the hand-written part: how to add an MCP server (including
  how to translate the `mcpServers` JSON most READMEs show), how to add a
  provider, how to widen the sandbox narrowly (answer once, then save for a
  session, before writing a config line; one folder before `mode = "off"`),
  how to write and propose a tool or wake script, and project versus global
  settings. A guide never repeats what section 1 generates (key lists,
  defaults, tool names). It points to the reference topic instead.
- **Guides are tied to code by content** (ADR 0031): each declares
  `depends:` and carries `verified_deps`. The `map` gate fails when a
  dependency changes until someone rereads the guide and records the new
  fingerprint. Changing a feature thus includes rereading its guide.

### 3. The panel says what will happen, in construct's words

This amends ADR 0098's grant panel.

- Under the diff, each grant unit gets one line written by construct from
  the class table and the key's doc, never from the model's text, for
  example `tools may write /private/tmp`. The model's explanation of its
  change is not shown in the panel.
- Paths are shown resolved (`~`, symlinks, relative paths). A path that
  resolves differently from how it is written shows both.
- If a higher layer sets the key (the environment, or the project file when
  the edit is to the global file), the panel says the change won't take
  effect while that layer sets it.
- The answers are `once` (write the file), `session` (apply for this
  session, write nothing) and `deny`. `session` is offered only where the
  key can take effect in a running session (sandbox places, `[mcp.<name>]`,
  permission allows); elsewhere the panel offers `once` and `deny`. These are
  the existing verdicts, so the ACP wire does not change.
- ADR 0098 stays in force: the file is checked again before writing, the
  bytes written are the approved ones, and only the person at the keyboard
  answers.

### 4. Loosening the sandbox becomes a grant asked on its own

This amends ADR 0098's locked list.

- These move from locked to grant: `[sandbox] mode`, `fallback`, `network`;
  removing a `[sandbox] deny_read`, `[permissions] deny` or `[permissions]
  ask` entry; `[permissions] mode`.
- Each is asked alone, never batched with other changes, with `once` and
  `deny` only. The panel carries one red line stating the effect in
  construct's existing words (for `mode = "off"`: tools run with your own
  permissions: every file you can reach, the network, and construct's own
  keys). No rule, mode or classifier answers it, and a headless run refuses
  it.
- **These stay locked:**
  - Any path that is, is inside, or holds a protected place: credential
    roots, the bench key files (ADR 0004), and construct's own home, since
    opening the home would let the agent edit settings without the broker.
  - `llm`, `[hub]`, webhook listeners, `github_gateway` and what Deck's
    runtime sets. These wire up other processes and machines, not the
    user's own boundary.

### 5. A project settings layer, outside the repository

- `$CONSTRUCT_HOME/projects/<id>/config.toml` is a settings layer between
  the global file and the environment:
  baked < stamped < global < project < env. A scalar overrides the global
  value. Allow and deny lists add to the global lists, so a project can
  never erase a global deny.
- It is edited the same brokered way as the global file (`read` and `edit`
  at its path), with the same classes. The panel title names the file.
- **The repository is never a settings layer.** `.construct/config.toml` in
  a checkout is not loaded. A cloned repo would otherwise configure the
  agent that opens it, and the agent can write the workspace with plain
  `edit`, bypassing the broker. This extends ADR 0083 §2 from
  `[permissions]` to every key.
- The agent knows the two files apart up front. The settings line names
  both when a project applies, `construct docs` shows the layer behind each
  current value, and the skill explains which file to edit for "here" and
  which for "everywhere".

### 6. Measured before it is accepted

The skill-index line and the guides change what the model sees, so they need
tier 2. New `bench/tasks` directories, each with a `check.sh` that scores
the resulting `config.toml`, project file or script kit (never the
transcript), are run with and without the skill and judged with
`bench.py compare`:

- add an MCP server from its README's JSON;
- let tools write `/tmp`;
- add a local provider;
- write a project tool script from a description.

The existing task set must show no regression from the extra index line.

## Consequences

- **Easier:**
  - An agent can configure construct from the binary alone, offline, for
    the version that is installed.
  - Keys and tool names in the docs cannot drift, because nobody writes
    them by hand.
  - A user sees what a change will do, in construct's words, before
    approving it.
  - The sandbox's switches can be loosened through a question instead of
    by hand.
- **Harder:**
  - Every config field needs a doc comment before CI passes.
  - A PR that touches a guide's dependency must reread the guide.
  - `construct` becomes a reserved skill name.
  - The first request grows by one index line, so the golden snapshots are
    re-recorded.
  - The project layer adds rules for how project and global settings merge,
    which the docs have to explain.
- **Ruled out:**
  - Hand-kept key or tool lists in the prompt, the guides or the docs site.
  - Settings committed to a repository.
- **Revisit:**
  - If benches show models don't load the skill when they need it, consider
    a pointer in the settings line.
  - If a sandbox-off panel is approved and later regretted in practice,
    lock it again.
  - If users want to share inert project settings through git, add them as
    a proposal the user approves, as scripts work (ADR 0079).

## Evidence

None yet. This ADR is proposed. Background: #555 and ADR 0098 (brokered
edits), #143 (MCP hot reload), and the cua-driver request that started
0098, where the agent wrote a snippet into the repository for the user to
copy. The section 6 bench results and the PRs for each section will be
added when this is accepted.
