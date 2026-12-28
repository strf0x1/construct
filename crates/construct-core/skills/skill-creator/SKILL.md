---
name: skill-creator
description: Create or refine a reusable construct skill through a guided workflow. Use when the user asks to make, save, or improve a reusable skill, or just worked through a repeatable procedure; do not use for ordinary one-off tasks.
---

# skill-creator

Turn a repeatable procedure into a reusable construct skill: a `SKILL.md`
with frontmatter, plus optional support files. A skill is loaded when the
user runs `/<name> <request>`, so write it for the next run, not this one.

## 1. Check existing skills first

Call `skill_manage` with `action: "list"` before writing anything. If an
existing skill covers the same work, patch or extend it instead of creating
a duplicate; say which one you chose and why.

## 2. Decide the scope

- `"project"` — procedures tied to this repository: build and release steps,
  repo conventions, project landmines. Stored in the repo's project kit.
- `"global"` — reusable cross-repo workflows. Stored in `$CONSTRUCT_HOME/skills/`.

State the scope before you write, and use it in every `skill_manage` call.

## 3. Gather specifics

If the user named a workflow, or you just worked through a repeatable
procedure in this session, draft from the concrete commands and pitfalls
already observed. Otherwise ask 2–4 brief, concrete questions and wait for
answers before writing: the trigger, the scope, the exact commands and
pitfalls, and how success is verified.

## 4. Author a concise SKILL.md

- `name`: lowercase letters, digits, and dashes only (`a-z0-9-`, max 64
  chars), named for the class of work — not a single PR or ticket.
- `description`: under 300 chars. Construct has no per-turn router (ADR
  0081): models see only `name` and `description` in the session skill
  index, so state plainly when to use it and when NOT to use it (especially
  if a similar skill exists). Keep steps out of the description.
- Body: the trigger and preconditions, numbered steps with exact commands,
  pitfalls actually hit, and how to verify. Keep it short — every extra
  step costs tool calls on every future run. Put lengthy references,
  templates, or helper scripts in support files under `references/`,
  `templates/`, or `scripts/` via `skill_manage` (`action: "write_file"`).
- Hygiene: construct runs `guard::check` on every skill write. Never embed
  API keys, tokens, passwords, or private secrets; state where the
  credential comes from (for example, a `secretspec` entry or an env var).

## 5. Write and verify

Create or update with `skill_manage` (`action: "create"`, `"patch"`, or
`"edit"`), never raw file tools or `bash` — the skill library lives outside
the workspace. Then load the saved skill back with `skill`
(`name: "<name>"`) to confirm the frontmatter, linked files, and
readability. Report the saved name, its scope, and how to invoke it:
`/<name> <request>` or `/skills <name>`.
