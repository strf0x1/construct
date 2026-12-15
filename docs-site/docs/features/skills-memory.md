---
title: Skills and memory
---

# Skills and memory

A fact belongs in memory. A repeatable procedure belongs in a skill. Try these as separate requests, using the actual conventions in your project.

> Remember that this project uses make check for the full test suite.

> Write a project skill called release-check. Read the changelog, compare its version with the package manifest, then report any mismatch. Don’t publish anything.

Once the skill is saved, open a new session in the same project. Find it in `/help` and run `/release-check`. Check that the report names both files and their versions.

Construct stores memory and skills under `$CONSTRUCT_HOME`. Keep credentials in the [keyring](../secrets.md).

## Capped memory

Memory is a few files of entries separated by a line containing `§`. Each store has a hard character cap, and an entry that would overflow it is refused rather than silently truncated.

| File | Setting | Default cap |
|---|---|---|
| `USER.md` | `[memory] user_chars` | 1375 |
| `MEMORY.md` | `[memory] memory_chars` | 2200 |
| `$CONSTRUCT_HOME/projects/<id>/NOTES.md` | `[memory] project_chars` | 1500 |

The prompt gets a snapshot of all three frozen at session start, so the cached prefix holds for the whole session. Writes land on disk immediately but show up at the next session, so a memory write never invalidates the cache mid-session.

The `memory` tool is the model's way in, behind the `memory` feature. It takes a `target` of `user`, `memory` or `project`, and operations with an `action` of `add`, `replace` or `remove`. `replace` and `remove` name the entry by a unique substring in `old_text`. `/memory` in the TUI and `construct memory` print the same blocks the prompt would use, each titled with its use of the cap.

## Project facts and conventions

A repository with a project kit (`$CONSTRUCT_HOME/projects/<id>`) gets a place for facts true only there: a build command, a naming rule, a value the user supplied. Under the default strategy these are playbook bullets kept beside the project and replayed into the system prompt whenever construct runs there. A procedure for one kind of task is a project skill instead, with a short pointer bullet saying which skill to load.

## The skill library

A skill is a directory with a `SKILL.md` whose frontmatter carries a `name` and a `description`, plus optional `references/`, `templates/` and `scripts/` files. Nothing is bundled: the library starts empty. Skills live in `$CONSTRUCT_HOME/skills/` (global) or in a project kit's `skills/` directory. The project's skills are the ones the prompt block points at.

The description is how a skill is found. A model deciding whether a skill fits sees only the name and the description, so a description states plainly what situations the skill is for; the steps stay in the body.

Two tools write and read the library, behind the `skills` feature. `skill { name, file? }` loads a skill's `SKILL.md` or one linked file, takes nothing else, and is read-only. `skill_manage` takes an `action` of `create`, `patch`, `edit`, `write_file`, `remove_file`, `delete` or `list`: `create` takes a full `SKILL.md` with frontmatter, `patch` takes `old_string`, `new_string` and an optional `file`, `edit` rewrites, and `write_file` adds a support file.

Deletes are archives. `delete` removes the skill from the live library but keeps it on disk, and `absorbed_into` can name the skill that took over.

Each skill carries usage stats: views, patches, creation, last use and whether it is pinned. `construct skills list` prints the library with view counts and pin marks, and `pin` or `unpin` protects a skill from the curator.

A person can run a skill directly: `/skills` lists them, and `/<skill> <request>` sends one user message holding the skill's `SKILL.md` and the request. The skills group turns on automatically in a project that has skills.

## The learning pass

Learning runs after a session, never in the middle of one. It is a background task in the TUI and a detached process after a headless run, so quitting never waits on it. The detached learner waits until the session has been quiet for `CONSTRUCT_LEARN_DEBOUNCE_MS` (20000 by default). `construct learn --session <id>` runs the same pass by hand, and `--curate` also runs the curator.

`[learn] strategy` decides how a session becomes knowledge. The default is `hybrid`: one reflection per session sends each lesson to the store its shape belongs in, a fact, value, convention or pitfall to a playbook bullet and a procedure to a project skill plus a pointer bullet. `hybrid` reflects only when there is something to learn. The gate fires on any of: the usual gate (Jev or local), a follow-up, a failed tool call, or a loaded skill, so a smooth session costs no model call. Only the strategy in use adds to the prompt: `hybrid` and `playbook` share the bullet block, `workflow` has its own, and `skills` and `corrections` add nothing.

The other strategies are `skills`, `corrections`, `playbook` and `workflow`. `skills` and `corrections` go through the review path, where a skill is written only from recurrence: what a session taught goes into an observation ledger, and a new skill is written only once the same problem class has come up in another session. A loaded skill that turned out wrong can be patched at once. Under `hybrid` the ledger and recurrence gating do not run; the curator still does.

The curator tends agent-written global skills only, skipping pinned and human-written ones, merging duplicates and retiring the unused. Its deletes are archives like any other.

## The Jev gate and the guard

`[jev]` controls the only thing that asks Jev, the learning gate. `mode = "auto"` (the default) asks Jev when `TYPESAFE_API_KEY` resolves; `mode = "off"` never does, and the gate falls back to local heuristics. `model` defaults to `jev-latest` and `url` to the System One endpoint. Jev has a state budget, a failure breaker and a log.

Before anything is stored, it passes `guard::check`, which refuses prompt-steering text and credentials: known key formats, URLs with a password, secret-named `name=value` pairs. It keeps placeholders and project values a user gave, such as a port or a seed. The check runs on memory, playbook bullets, workflow steps and every skill write.

## Config and verify

```toml
[memory]
user_chars = 1375
memory_chars = 2200
project_chars = 1500

[learn]
enabled = true                # default; learning runs after every session
strategy = "hybrid"           # skills | corrections | playbook | workflow
memory_every_turns = 6
skill_every_tool_calls = 10
curator_every_days = 7
model = ""                    # empty uses the session's model

[jev]
mode = "auto"                 # "off" never asks Jev; the gate uses local heuristics
```

```sh
construct skills list
```

That prints every skill in the global library with its view count, pin mark and description. `construct memory` prints the three stores with their caps, and `construct learn --session <id>` runs one pass over a journaled session so you can see what it keeps.
