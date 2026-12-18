# 0098 — The agent edits config.toml; construct brokers the edit

Status: accepted. 2026-12-17. Amends ADR 0083 §1–2 and ADR 0016 for one
file, `$CONSTRUCT_HOME/config.toml`. Implements #555.

## Context

An agent asked to "add the cua-driver MCP server" couldn't. `config.toml`
lives in construct's own home, which ADR 0083 §1–2 keeps from the file tools
and the shell, and every attempt (`glob`, `ls`, `cat`) was refused. The agent
ended by writing a snippet into the repo for the user to copy by hand. MCP
hot reload (#143) would have picked the entry up; the agent just had no way
to write it.

A dedicated "request a setting" tool works only for a model that thinks to
call it. Every other approval in construct is triggered by the action itself
(file tools, the shell gate, operations). TOML is structured, so construct
can compare the old and new file key by key and decide per change, which
free text would not allow.

## Decision

- **The file is brokered, not opened.** `read` (and the content search) may
  open exactly `paths.config()`, as a view: `[mcp.*].env` values read as
  `<hidden>` and every other string passes through the session's redactor.
  `edit` and `write` at that path don't touch the disk: they hand the file as
  the model wants it to `config_edit::Broker`, which
  1. puts back each hidden value the model left alone (found by key path; a
     placeholder anywhere else is refused, never written);
  2. loads the result with the startup loader (`Config::load_text`), so
     broken TOML or a config that fails validation goes back to the model and
     nothing is written;
  3. compares it with the file it was made from, unit by unit, and sorts each
     change into a class;
  4. asks once for the grants, then checks the file on disk again and refuses
     with "changed since you read it" if the user edited it meanwhile;
  5. writes atomically: the whole edit when all of it was accepted, otherwise
     the accepted units laid into the file on disk with `toml_edit`, so the
     user's comments and ordering survive. A part that would not load
     without the refused rest is not written at all.

  A `write` is judged against the file as the model last read it, so a
  change the user made in between is never silently reverted.
- **Three classes, in code beside the config types** (`config/class.rs`).
  Each key path has a class by direction (what adding or setting is, and
  what removing is):
  - **Inert** (model, limits, compaction, context, learning, TUI, `[tools.web]
    search`, …): applied without asking.
  - **Grant** (anything that widens access): `[mcp.<name>]` added or changed,
    additions to `[sandbox] allow_read`/`allow_write`, `[permissions] allow`,
    `[github] allow`/`repos`/`mode`/`token`, `[permissions] classifier`,
    `[[wakes]]`, switching a disabled tool back on, `[jev] url`, and any key
    the table doesn't name. One question shows the TOML diff of all of them;
    the answers are once or deny, and only the person at the keyboard gives
    them (no rule, mode or classifier).
  - **Locked**: `[sandbox] mode`/`fallback`/`network`, removing a
    `deny_read`, `[permissions] deny` or `ask` entry, the default permission
    mode, `llm`, `[hub]`, and what Deck's runtime sets. Refused with the
    reason, whatever the mode.

  Removing an allow entry or an MCP server narrows access and is inert;
  removing a deny is locked. **An unclassified key is a grant (fails
  closed)**, and a test drives the `Config` derive's own `Deserialize` to
  list every key path and fails on one the table doesn't name, so a new
  field breaks CI until it is classified.
- **Where secrets go.** The broker compares every (secret, destination) pair
  before and after: the top-level endpoint, each provider, each model entry
  with its own url, `[jev] url` for `TYPESAFE_API_KEY`, literal headers, and
  each MCP server's `secrets`. A change that creates a new pair is a grant
  even if its key is inert, and the question names the secret in bold with
  where it would go. A brand-new secret name counts too: the broker can't
  tell whether it resolves without asking the keyring, so it asks the user.
- **Protected places stay out of reach.** An added path in `[sandbox]` or an
  MCP entry's lists that is, is inside, or holds a protected root
  (`grants::protected`, construct's home included) is locked. A prompt is
  still not a way in (ADR 0016), and the shell still can't write the file.
- **`[permissions]` still never lives in agent-writable repository files**
  (ADR 0083 §2): the broker writes only construct's own `config.toml`, and
  only what the user approved.
- **What the agent and the user see.** The tool result has one line per
  changed key: `applied`, `applied (next session)`, `approved`, `denied by
  user`, `refused: <reason>`; nothing written is an error result. Inert
  changes add one notice line to the TUI (`config: model → "x" (next
  session)`). Each change is an `Event::Operation` with `operation =
  "config.edit"`, `scope` the key, `decision` `applied`/`approved`/`denied`/
  `refused`. Headless runs apply inert changes and refuse grants like any
  unanswered ask.
- **Approvals carry into the session.** An approved `[mcp.<name>]` entry is
  handed to `Perms`, and the next turn's reload starts that exact entry
  without a second question; approved sandbox places are reachable at once.
- **The prompt says where.** One line in the system prompt names the path:
  `- Your settings are in <path>; change them with edit. Changes that widen
  access ask the user.` No list of keys: the tool results teach that. The
  shell's construct-home note names the file and the edit tool.

## Consequences

Easy: "add this MCP server", "use model x", "let tools read ~/notes" are one
edit and at most one keypress, and the classes are reviewed in code, not
drifting in a prompt. Hard: a new config field must be classified before CI
passes. A comment-only edit is written whole; a partly refused edit keeps
the user's text and drops the model's other text changes. The bold-secret
rule asks for a keyless-looking provider whose default secret name
(`<NAME>_API_KEY`) is new. Revisit the class of a key when a user reports a
prompt that guards nothing, or a setting that widened access without one.

## Evidence

- Unit: `config::class` (every key classified, table names real keys, places),
  `config_edit::{view, diff, judge, apply}`, the TUI's `overlays/ask/diff`.
- E2E: `crates/construct-dev/tests/config_edit.rs` (inert applies with
  comments kept; headless grant refused; `~/.ssh` locked without a question;
  broken TOML writes nothing; the shell note names the edit tool and `read`
  hides env values; an approved MCP server starts next turn with no second
  ask; a provider url change names `WORK_KEY` and a denial writes nothing).
- Drive: `.agents/skills/verify-construct/recipes/config-edit`,
  `docs/feature-map/config-edit.md`.
- Golden snapshots: the first request gains the one settings line (+107
  bytes in `plain_turn`), re-recorded with `cargo xtask snapshots`.
