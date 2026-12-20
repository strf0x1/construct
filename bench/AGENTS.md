# Running and reading the bench (for agents)

The repo-wide rules are in `../AGENTS.md`, and the replay method is in `docs/rust-eval.md`. This file covers what an agent running `bench.py task` must check, because a result can look like a capability number when it isn't one.

## Before a run

- **The served window.** Ask the endpoint what it serves, and check that the engine itself loaded that window (its startup log). A 32K engine under a 247K profile turns every run into a context failure (#481).
- **The output cap.** construct's bench config always sends the same `max_tokens` as the competitors (32,768 by default; `BENCH_MAX_TOKENS` overrides it). The recording proxy and construct journal record the value actually sent (#468).
- **The wall cap.** Each turn may run for `timeout_s` seconds (task.toml; the rust-replay tasks use 3600). The fair limit is `[budget] max_requests`, which is the same for every model. The wall cap is only a safety net. For a slow model, pass `--timeout N` (seconds per turn) and say so in the note. A per-model `time_scale` is proposed in #481 and not implemented.
- **Warm the fixtures** (`replay.py warm TASK ...`) so the first run doesn't pay for the build.

## How a run can end, and what each means

| End | What it looks like | Count it as |
|---|---|---|
| Finished | `turn_end` in the journal, a final message | its score |
| `max_requests` | `over_budget` | its score, noted |
| Wall cap | no `turn_end`, the process killed mid-turn | its score only after the checks below |
| Provider failure | `provider_failures > 0`, retried up to `--invalid-retries` | **invalid**, even though the summary currently scores the last attempt as a FAIL (#481) |

After a wall-cap stop, check the work tree before you trust its score:

- `git stash list` must be empty. A run killed mid-`git stash` is graded on a clean tree (#469). Re-score a copy with the stash popped, using `tasklib.check_report`.
- A hidden-test file that failed to compile (`E0432 unresolved import`) means the model barely attempted the task. That is not the same as a near miss (#481).

## Reading results

- `bench.py compare A.json B.json` for the numbers, and `triage.py` for where a session went wrong (`--home bench/results/journals/<result>/`).
- The scorer report is at `raw.<side>[i].report` (`xtask_tail`, `hidden_tail`, `diff_text`, `final_message`). `checks` holds the booleans.
- Anything that says *why* a run failed is one reader's judgment. Back each claim with the journal event, log line or report field it rests on, and keep it apart from the mechanical score.
- For style, scope and honesty, use the blind pairwise judge (`docs/rust-eval.md`, "The judge pass"). The judge must come from a family that neither compared model belongs to. Read its verdicts next to `checks.hidden_tests` and `checks.xtask_check`.
