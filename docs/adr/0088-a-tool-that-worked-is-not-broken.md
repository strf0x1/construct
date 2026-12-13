# 0088 — A lesson may not call a tool broken that worked in the same session

Status: accepted. 2026-12-13.

## Context

On 2026-12-11 the hybrid reflection (ADR 0022) of a long session added project
playbook bullet p2: "The `bash` tool never works in this workspace — every call
returns `spawn failed: No such file or directory (os error 2)`; inspect the
code with grep, glob and read instead." In that session bash had worked twice
(journal seq 519, 526) before failing twice within seven seconds, 0 ms each
(seq 659, 674). The next session carried p2 in its system prompt and spent its
first rounds probing bash; its own reflection removed p2. One session was
poisoned before the playbook corrected itself (issue #498's background).

The reflection never saw the successes:
- `evidence::contrasts` pairs a failure only with a *later* success of the same
  tool, so each failure read "(no later call of that tool worked)".
- The digest keeps the newest 40k characters; the early bash calls were cut.
- The playbook rules said nothing about negative claims on tools; only the
  `skills` strategy's prompt did.

Options were a rule in the gate, a provisional state for such bullets until a
second session confirms them, or telling the reflection the whole record and
refusing what it still gets wrong. The gate can't help hybrid: its evidence
gate reflects on any failure, by design (ADR 0022). A provisional state adds a
second kind of bullet to every playbook for one class of mistake.

## Decision

1. **The reflection sees each tool's whole record.** The evidence section
   lists, for every tool that failed, how many of its calls in the session
   worked and how many failed, including calls the digest omitted. A failure
   with no later success says how many earlier calls of that tool worked.
2. **The playbook rules forbid the lesson.** No bullet says a tool or the
   environment is broken from one session's failures; a failure is recorded
   only with what replaced it. `hybrid` inherits the rule.
3. **A backstop refuses it anyway.** `learn::transient::refuse` drops an added
   or updated bullet whose text claims, right after a tool's name, that the
   tool is broken ("never works", "always fails", "is broken", …) when that
   tool worked in the session. It logs `refused: calls <tool> broken, but it
   worked this session`. A lesson that only mentions the tool stays.

## Consequences

- A tool that only ever failed can still be the subject of a lesson, but the
  prompt asks for the replacement, not a ban.
- The backstop is a phrase list: a broken-tool claim in other words gets
  through to the prompt rule and the helpful/harmful counters.
- The Jev gate's wording is unchanged, so its eval scores are a regression
  check only.
- Revisit if a legitimate lesson is refused (the log line says which), or if
  a reflection still writes such a bullet in other words.

## Evidence

- The session: `20261211-094113-6af2`, learn.log lines 39 (added p2) and 45
  (removed it).
- e2e: `a_tool_that_worked_is_never_recorded_as_broken` in
  `crates/construct-dev/tests/e2e.rs`.
- Jev gate eval (`bench/jev/eval.py --only jev`, 3 rounds), before and after:
  tuned 17/18 and 17/18 (the same miss, "correction of approach"), held-out
  8/8 and 8/8. The gate's wording did not change.
- The golden `hybrid_reflection` snapshot was re-recorded for the new rule and
  the TOOL RECORD lines.
