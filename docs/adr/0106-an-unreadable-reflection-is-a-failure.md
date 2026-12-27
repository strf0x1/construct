# 0106 — A reflection that can't be read is a failure, and it always sees what the session was for

Status: accepted. 2026-12-27. Amends 0022 (when a session counts as
reviewed).

## Context

In December 2026 the user asked construct to upgrade its peers in four
sessions. The learner saved nothing from any of them; the last two took 97 and
81 tool calls, and the fourth spent 10 `journal_query` calls, mostly on
recovering how the third had done it. Replaying those two sessions offline
against a scripted model showed two faults:

- **The request was missing.** The digest keeps the newest 40k characters. In
  both long sessions that dropped the user's opening request, and a session
  reviewed in stretches loses it from every stretch after the first.
- **An unreadable reply meant "nothing".** `ask_json` read any reply without a
  parseable object as `{}`. A reply cut off by the 3,000-token cap, or prose,
  logged "Nothing to save." and marked the session reviewed. #570 had already
  seen reasoning use up 4,000 tokens before the first brace.

## Decision

1. **A review is of a `learn::Stretch`**: the unreviewed messages plus the
   session's opening request. A digest that doesn't hold the request opens
   with it, inside the same character budget.
2. **`learn::ask` returns an answer or an error.** A reply cut off by its cap
   is asked for again with twice the cap; one that isn't the JSON asked for is
   asked for again with a note saying so. A second bad reply is an error. An
   empty object is a valid answer and costs no second call. The cap is 8,000
   tokens, less for a window under 32k.
3. **A failed pass is not a review.** `reviewed_seq` moves only when a pass
   succeeds. A live pass that failed is taken back into the next live pass, or
   handed to `construct learn` at exit. A failed detached pass leaves the
   session for `construct learn --session <id>`; nothing reruns it by itself.
4. **A script proposal that fails is logged and does not undo the lessons the
   strategy saved in the same pass.**

## Consequences

- A pass can cost a second call, only after a reply that was lost before.
- A model that never answers in JSON now logs a failure on each pass instead
  of "Nothing to save.".
- The gate is unchanged: a session with no failure, follow-up or loaded skill
  is still not reviewed, so a procedure found without a hitch is not learned.
- Nothing here notices that a task has come up before; that is separate work.

## Evidence

- Sessions `20261220-031742-f736` and `20261223-234910-449e`.
- e2e: `crates/construct-dev/tests/learning.rs`. Unit: `learn/stretch.rs`,
  `learn/ask.rs`, `agent/learn.rs`.
- Tier 2, DeepSeek v4.1 Flash 1214, `construct learn --session` replayed five
  times per arm from an empty kit. Runs that wrote a skill:

  | Session | main | with this change |
  |---|---|---|
  | `449e` (upgrade) | 0/5, all five replies cut off | 5/5 |
  | `f736` (upgrade) | 2/5, the other three cut off | 5/5 |
  | `e45e`, `72ea` (nothing to make a skill of) | 0/10 | 0/10 |

  Replaying `f736` then `449e` in one home updated the first skill in place,
  3 of 3. The journals are private, so this isn't a committed bench task.
- learn-tally-long, local gate, 3 rounds per arm: 30/30 passed, 0.22
  corrections per later session and $0.005 a session on both. No reply was cut
  off there on main, so that suite can't see this fault.
- Not measured: what restoring the request adds by itself, and whether the
  skill shortens the next upgrade.

## Rejected

**A prompt rule saying that a procedure the agent worked out itself can be a
skill.** With it, the two upgrades wrote a skill in 9 of 10 replays; without
it, 10 of 10. The existing wording already allows it once the reply fits.
