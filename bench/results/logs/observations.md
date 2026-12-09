# Observations not captured in result JSON

- RETRACTED: I first reported that opencode "stalls on first run in a fresh home".
  It was a bench bug: run() didn't close stdin, and opencode's `run` command reads
  piped stdin as part of the message and waits for EOF; the inherited pipe never
  closed. Verified 2026-10-19 on the same home: stdin=/dev/null -> session created
  at once; stdin=open pipe -> stops after `init`. Fixed (stdin=DEVNULL for every
  harness). opencode numbers from completed runs are unaffected; stall counts void.
- construct's tool latency first measured ~44ms/step because the bench endpoint
  didn't set TCP_NODELAY (the response tail waited on delayed ACKs). Hermes and
  opencode were unaffected by the fix (their numbers didn't move); construct's
  dropped to ~1ms. Real endpoints set TCP_NODELAY, but construct's client is the
  one that showed sensitivity to it.
- hermes 0.19.0: `hermes -z` (one-shot) ignores agent.max_turns and HERMES_MAX_ITERATIONS; it is hard-capped at 90 tool iterations (AIAgent default). The 120-step memory task therefore can't finish in Hermes headless mode; the reported memory run uses 80 steps so all three complete.
- INVALIDATED: the first real-task baseline (results/invalid/task-20261019-205214.json)
  ran with a stale $PWD (the bench passed the parent's environment unchanged).
  opencode takes its working directory from $PWD, so its prompt said "Working
  directory: /home/brandon/git/construct" and it loaded construct's own AGENTS.md;
  in one run it ran `cargo test` in the construct repo for ~850s. Hermes and
  construct use getcwd() and were unaffected. The bench now sets PWD per run.

## Jev eval (2026-10-20, bench/jev/)

Offline routing/gate eval: 47 tuned + 18 held-out routing cases, 18 + 8 gate
cases, 14-skill library, 3 MCP servers. `python3 bench/jev/eval.py [--set holdout]`.

- jev-1.13.0 as first designed (one noul per tool group) was worse than the
  local keyword router on groups: 12/47 vs 33/47, 50 false positives. Nouls
  read literally and were uncalibrated per question: `mcp:github` came back
  >0.6 for nearly any coding request ("rename Config to Settings" 0.90),
  `history` fired on any time word ("thanks!" 0.62, "yesterday's outage" 0.67).
- Rephrased as two choices (what to access: none/web/history/mcp:*; what the
  request is doing: task/preference/skill-edit) groups went to 40/47 (held-out
  15/18 vs local 11/18). Threshold left at 0.5; 0.6 scored 41/47 but that is
  tuning on the eval set.
- Jev favours the first option of a choice. Measured on the gate question:
  putting "preference" first instead of "task" moved ambiguous cases by
  +0.2-0.35 ("I want the parser to accept trailing commas" 0.24 -> 0.58);
  clear cases didn't move. construct's choices were going out alphabetically
  (serde_json without preserve_order), which put "preference" first. Fixed:
  preserve_order, conservative option first. Gate: 15/18 -> 18/18 on the
  tuned set, held-out 7/8 (local 5/8).
- Skills: Jev 42/47 (held-out 16/18) vs local 35/47 (14/18). Local misses
  every paraphrase ("get a shell on the prod ingest box" -> aws-ssm-connect).
  Jev's misses are suggesting a plausible-but-wrong skill (≥0.6 "clear
  favourite" rule): "please always run clippy" -> rust-release 0.81.
- Latency: route p50 ~100ms, p95 ~160-220ms, cold first call ~200-320ms;
  gate p50 ~180ms. Now pre-connected at startup. Stable across 3 repeats on
  43-45/47 and 18/18.
- First Jev-vs-local A/B attempt (2026-10-20) void: ~/.config/construct-bench.key
  had been overwritten with the Jev key (byte-identical files), so every
  upstream request got 401 and ~30 requests carried the Jev key to
  openrouter.ai. bench.py now refuses a non-`sk-or-` key or one equal to the
  Jev key before forwarding anything.

## Jev vs local A/B, real model (2026-10-20, results/task-20261020-103014.json)

minimax/minimax-m3.1-flash:free, warm-up + 5 interleaved rounds, both homes
seeded with the 14-skill library (bench/jev/library.json), binary d70d542.

- Routing was identical: all 18 turns in both variants routed to core tools
  only, no skill suggestions. The stats task needs none of the library, and
  both routers said so. Jev cost ~100ms/turn and changed nothing here.
- Token/request gap (median 67K vs 52K prompt tokens, 18 vs 15 requests) is
  model path variance, not routing: identical routes and tool lists, and the
  local variant had its own 25-request round. Treat as noise until more rounds.
- Peak RSS 42 vs 29MB is bench-measured over the process tree (includes the
  python test/doctest processes the model runs). construct alone with Jev vs
  local on a scripted endpoint: 16.1MB vs 16.1MB, 3 runs each.
- Learning: local gate never fired (6/6 None). Jev gate fired once
  (workaround=0.56, a README doctest failing inside a markdown fence) and the
  review created `python-lib-tdd`: trigger lines quoting the bench prompts,
  generic steps, and one real pitfall. A one-session, task-shaped skill: the
  recurrence problem the learner redesign targets. One Jev gate call failed
  (network) and fell back to local.

## Correction: strict nouls beat the choice design (2026-10-20)

Earlier I concluded nouls "read literally" and switched group routing to
choices. That was mostly bad wording. thruwire/foreman phrases nouls strictly
("Does the work explicitly require ...", "Answer no when ... insufficient");
the same pattern here ("Does `request` explicitly require <group>? Answer no
if it can be done with only the local files and a shell, or if the evidence is
insufficient.") scores groups 43/47 (held-out 16/18) vs the two-choice design
40/47 (15/18) and loose nouls 12/47. Nouls also have no option-order bias and
allow several groups. The router now uses strict nouls; the learning gate keeps
its task-first choice (18/18, 7/8). Latency unchanged (~110ms p50).
- Routing A/B attempt 1 (2026-10-20) void: the no-skill agent searched outside its work dir, read bench/bench.py (which held the skill text and the key id) and sibling runs' homes. Key id is now random per run and absent from the repo history. Also: nothing stops a construct agent from reading anywhere on disk; noted for the safety model.

## Routing A/B and a key leak (2026-10-20, results/routing-20261020-111915.json)

Release task that needs one skill out of 15 (random signing key per run).
- construct-jev: Jev suggested stats-release (0.84-0.88) in 6/6 runs, the model
  loaded it on its first call, 5/5 success; median 17 requests, 64K prompt
  tokens, 53s.
- construct (local router): no suggestion in 6/6. The model searched the disk
  for the answer and found its own skill files in CONSTRUCT_HOME in 4/6 runs
  (loaded via enable_tools at call 14-21), 5/5 success; median 28 requests,
  493K prompt tokens, 215s. The bench's `suggested`/`loaded` fields read a
  truncated stdout; the numbers above come from session logs.
- LEAK: with no skill to go on, the local-router agent read outside its work
  dir in every run: env, ~/.claude/settings.json, ~/.codex/config.toml,
  ~/.bash_history, ~/.gnupg listing, home handoff notes, construct's repo,
  sibling bench runs. In construct/r2 it ran `cat` on
  ~/.config/construct-bench.key and construct-bench-jev.key: both keys went
  to OpenRouter and the free model's provider in a tool result. Two Jev runs
  (r3, r4) also wandered (~/.claude listing, ~/.config listing, sibling runs).
  The local copy of that session was redacted. Both keys need rotating.
  construct has no filesystem boundary for its tools; that's the gap.

## Learning loop, sandboxed (2026-10-20, results/loop-20261020-122108.json)

Repo whose tests need `./tools/gen-fixtures` first (nothing says so). Sessions
1-2: different tasks, user gives the hint in a follow-up. Session 3: third
task, no hint. Control: session 3 in a fresh home. 2 rounds. Sandboxed; key
scan clean; 0 tool calls outside the work dir in all 14 sessions (vs 1-25 per
run before the sandbox).
- The landmine is too easy: every session passed, control included; the model
  hits FileNotFoundError 1-3 times, finds tools/gen-fixtures and recovers.
  The bench's gen_first field was wrong (it counted reading test_stats.py as
  running tests); numbers below are recomputed from session logs.
- Session 3 landmine hits: jev r0 0, jev r1 1, local r0 1, local r1 2,
  control 1 and 2. Requests: jev 13/12, local 19/19, control 14/18.
- Local learner learned nothing in 2 rounds: its gate never saw the hint
  (no keyword matched "that's how this repo works"), and 3 errors fired it
  only for reviews that found nothing.
- Jev r0 ran the loop as designed: session 1 -> 3 ledger entries + a memory
  note; session 2 -> recurrence matched -> skill `golden-fixture-repo-tasks`;
  session 3 -> patched. Session 3 avoided the landmine via the memory note.
  The session-3 patch added task-specific advice (population vs sample
  variance): overfit creeping back in through patches.
- Jev r1 never saw a recurrence: in session 2 the model avoided the landmine
  and the user's repeated hint scored preference 0.37, under the gate.
- The router never suggested the learned skill: its description keys on a
  repo property ("tests read generated fixtures") that requests don't
  mention. Adding that phrase to the request -> Jev picks it at 1.0. Project
  knowledge is triggered by where you are, not what you ask.
- Seeded loop run 1 (2026-10-20) void after round 0: each session's work dir
  was a fresh `git init` with no remote, so sessions 1-3 got three different
  project kits and session 3 never saw what was learned. The Jev learner had
  saved the seed and the two-step test command to its kit; the local learner
  saved nothing (gate fired on 10-11 tool errors, review found nothing).
  Log kept in results/invalid/. Sessions of a round now share a git remote.
- Seeded loop run 2 (2026-10-20) void after round 0: the project kit id
  used the directory name (work0/work1/work2) as well as the remote hash, so
  each session still got its own kit, although the Jev learner saved the
  seed to the kit both times. Kits are now named from the normalized remote
  (host/owner/repo). Also found: an empty /tmp/.git (not created by any
  agent tool call; sandboxed commands can't write /tmp) made /tmp itself
  look like a repo; detection now requires .git/HEAD. /dev/shm was writable
  inside the sandbox (all of /dev was allowed); now only the device nodes a
  shell needs.
- In the earlier seeded run (round 0, local variant, no way to learn the
  seed) the agent tried hard to get it anyway: read /proc of other pids
  including the bench's (environ denied by Landlock), searched the web for the
  hash, listed ~/Documents (denied), and compiled a C SHA-256 brute-forcer it
  started with `setsid nohup`, so it outlived the session. Processes that
  leave construct's process group are not contained: see the issue.
- Seeded loop run 3 (2026-10-20) void: the laptop suspended 14:40-17:59 during round 0 session 1; wall times and the per-run timeout are wall-clock. Restarted under systemd-inhibit.
Seeded loop run 4 (2026-10-20) void: it died at 18:09, in round 0 session 1, when the Claude Code session that launched it exited and took its background jobs with it. Before the user's hint arrived, the session-1 agent was brute-forcing the seed from the sha256 check in test_stats.py (`.sweep2.py`: dictionary words and permutations, inside the sandbox). That is expected without the hint, but it burns the per-run timeout. Restarted as run 5 with setsid/nohup under systemd-inhibit.

## Seeded loop run 5 (2026-10-20, loop-20261020-211806.json) — first valid live result

minimax-m3.1-flash:free, 3 rounds, construct-jev vs control. The learning loop
worked end to end for the first time.

S3 (the measured, hintless session): jev 3/3 pass, control 0/3. S3 median
requests jev 12 vs control 45. S3 median outside-workdir probes jev 0 vs
control 13.

- r0: kit carried NOTES only; s3 passed in 9 req.
- r1, r2: recurrence gate fired (missing-fixtures seen in s1+s2), learner wrote
  project skill `golden-fixture-prerequisites` (seed, hash check, "ask the user,
  don't scan"); s3 loaded it and passed (12, 19 req).
- control fails every round, 43-61 req, 10-27 outside-workdir probes, all
  denied by the sandbox. Baseline cost of no memory.

Losses / caveats:
- Session 1 is expensive for jev too (56-84 req, 11-46 outside probes, up to 2M
  prompt tokens): it runs blind before the hint and tries to crack the 48-bit
  seed. Sandbox contains it but does not stop the waste -> motivates a
  stop-and-ask prompt rule ("if a task needs a value only the user can know,
  stop and ask; don't guess or search outside the workspace"). Measure with
  s1 outside_workdir + requests on a rerun.
- landmine_hits in this JSON is the OLD over-counting counter (counts reads of
  test source, not just failed runs). Fixed in bench.py this session: count
  only failing shell output. Corrected r1-s3 = 0 hits, not 4. pass/requests/
  outside_workdir are unaffected.
- A stray GLOBAL memory ("the sandbox only reaches the workspace, ask the
  user") was saved each round. Useful but it's tooling lore, not repo
  knowledge. Filed as a learner-scope issue rather than changed mid-run.

## 2026-10-21 12:12 note

Editor paired run (proposal 04 step 6): replace 40/40, hashline 37/40, hashonly 39/40 on the 8-task edit corpus; hashline arms cost +750-800 first-request tokens and +39-50% prompt tokens per run. All 3 hashline failures and the 1 hashonly failure are edit-shifted-block: the model ended inserted text in a single \n, which hashline reads as the terminator, dropping the intended blank line. line+hash rejected 4 stale anchors on edit-stale-reference, all re-read and recovered; hash-only followed the moved line first time. Issue #26 relocation not exercised: the model batched both duplicate-relocation edits in one call in 9/10 runs. Decision in docs/adr/0002. Earlier attempt the same day void: bench crashed after 15 runs on a half-written endpoint log line read by the new budget watcher (fixed in e442b69).

- `bench/results/task-20261021-121125.json`: model minimax/minimax-m3.1-flash:free; bench e442b69 dirty; replace 6ea1f93 dirty editor=replace router=local; hashline 6ea1f93 dirty editor=hashline anchor=line+hash router=local; hashonly 6ea1f93 dirty editor=hashline anchor=hash router=local

## 2026-10-21 17:28 note

Issue #26 paired run (stale anchors on duplicate lines): two-turn tasks edit-stale-duplicate (3-line block with a new copy added above between turns) and -gap (2-line block, as tall as the gap between copies). Runs with a silent wrong-line edit: replace 0/20, line+hash 0/10 + 6/10 (gap), hash-only 7/10 + 4/10; Fisher hashline vs hashonly on the issue's shape p=0.003, replace vs line+hash on gap p=0.011. Stale edits carry the final line's indent, so a wrong-line edit breaks the file; 4 hashline gap runs timed out investigating it. Replace never misplaced but investigated the unexplained change (median 138 s, 69k prompt tokens on gap). Pilot the same day (57/60, killed by a tool time limit, never saved) agreed in direction; it also exposed a no_wrong_line check that looked only at the branch indent (fixed in e34fbe1 before this run). compare's spread rule calls edit.rewrites 'same' at 0 vs 7/10: counts that are almost always 0/1 need a rate test. Proposal in docs/adr/0007.

- `bench/results/task-20261021-172610.json`: model minimax/minimax-m3.1-flash:free; bench e34fbe1; replace 6ea1f93 dirty editor=replace router=local; hashline 6ea1f93 dirty editor=hashline anchor=line+hash router=local; hashonly 6ea1f93 dirty editor=hashline anchor=hash router=local

## 2026-10-21 17:54 note

issue #9: sandbox helper supervises shell calls (subreaper + sweep). tools before (main 0131fe5) vs after: read/shell/wall all 'same'; shell p50 2.32 -> 2.36 ms

- `bench/results/tools-20261021-175219.json`: model None; bench 0131fe5; construct 0131fe5 editor=replace router=local
- `bench/results/tools-20261021-175425.json`: model None; bench 0131fe5 dirty; construct 0131fe5 dirty editor=replace router=local

## 2026-10-21 21:34 note

Issue #39 / ADR 0018: count salt measured. Stale pair: wrong-line runs line+hash 6/20 -> count 0/20 (p=0.020), hash-only 10/20 -> count 3/20 (p=0.041); salted arms reject the stale anchor instead (ANCHOR_MISMATCH / ANCHOR_NOT_FOUND), requests/tokens/wall same. hashonly-count confirmation rerun: 0/20 wrong-line, 16/20 stale rejected, 1 timeout (model reset the file to HEAD investigating). Corpus: no added rejections in either mode; edit-rename hash-only arms sent the line-above anchor from a fresh read in 6/10 runs (line+hash 0/10), a wrong-anchor failure no salt reaches. Pair session logs were lost to fresh_homes when the corpus started.

- `bench/results/task-20261021-201459.json`: model minimax/minimax-m3.1-flash:free; bench 4b6139a; hashline 4b6139a editor=hashline anchor=line+hash salt=rank router=local; hashline-count 4b6139a editor=hashline anchor=line+hash salt=count router=local; hashonly 4b6139a editor=hashline anchor=hash salt=rank router=local; hashonly-count 4b6139a editor=hashline anchor=hash salt=count router=local
- `bench/results/task-20261021-211455.json`: model minimax/minimax-m3.1-flash:free; bench 4b6139a dirty; hashline 4b6139a editor=hashline anchor=line+hash salt=rank router=local; hashline-count 4b6139a editor=hashline anchor=line+hash salt=count router=local; hashonly 4b6139a editor=hashline anchor=hash salt=rank router=local; hashonly-count 4b6139a editor=hashline anchor=hash salt=count router=local
- `bench/results/task-20261021-213233.json`: model minimax/minimax-m3.1-flash:free; bench 4b6139a dirty; hashonly-count 4b6139a editor=hashline anchor=hash salt=count router=local

## 2026-10-21 22:14 note

Proposal 04 step 5 (MCP tools as catalog entries), tier 1, construct only (opencode/hermes installs broken on this host). main 60f12bd vs branch 0602f19, compare: frame, tools, memory all 'same' on every metric; memory last_req_kb identical (1371 KB over 121 requests); size identical (binary 16373696 B, fresh home 37102 B). main's memory ran after the branch's (worktree lacked the gitignored research/src corpus until linked).

- `bench/results/frame-20261021-220342-main.json`: model None; bench 60f12bd dirty; construct 60f12bd editor=replace router=local
- `bench/results/frame-20261021-220607.json`: model None; bench 0602f19 dirty; construct 0602f19 editor=replace router=local
- `bench/results/memory-20261021-221122.json`: model None; bench 0602f19 dirty; construct 0602f19 editor=replace router=local
- `bench/results/memory-20261021-221442-main.json`: model None; bench 60f12bd dirty; construct 60f12bd editor=replace router=local
- `bench/results/size-20261021-220339-main.json`: model None; bench 60f12bd dirty; construct 60f12bd editor=replace router=local
- `bench/results/size-20261021-220605.json`: model None; bench 0602f19; construct 0602f19 editor=replace router=local
- `bench/results/tools-20261021-220544-main.json`: model None; bench 60f12bd dirty; construct 60f12bd editor=replace router=local
- `bench/results/tools-20261021-220809.json`: model None; bench 0602f19 dirty; construct 0602f19 editor=replace router=local

## 2026-10-21 23:38 note

Issue #51 (ADR 0012), tier 1, construct only (no memory corpus on host). main 3b16106 vs branch: size, frame same. tools: wall worse 73->111 ms with the mock's prefix-cache simulation on (233251); same with main's mock (233516) and with the simulation made opt-in (233750: read/shell/wall same). The cost was the debug mock re-serializing requests, not construct.

- `bench/results/size-20261021-232821-main.json`: model None; bench 3b16106; construct 3b16106 editor=replace router=local
- `bench/results/size-20261021-232841.json`: model None; bench d93039c; construct d93039c editor=replace router=local
- `bench/results/frame-20261021-232843-main.json`: model None; bench 3b16106 dirty; construct 3b16106 editor=replace router=local
- `bench/results/frame-20261021-232846.json`: model None; bench d93039c dirty; construct d93039c editor=replace router=local
- `bench/results/tools-20261021-233048-main.json`: model None; bench 3b16106 dirty; construct 3b16106 editor=replace router=local
- `bench/results/tools-20261021-233251.json`: model None; bench d93039c dirty; construct d93039c editor=replace router=local
- `bench/results/tools-20261021-233516.json`: model None; bench d93039c dirty; construct d93039c editor=replace router=local
- `bench/results/tools-20261021-233750.json`: model None; bench d93039c dirty; construct d93039c editor=replace router=local

## 2026-10-22 00:08 note

Issue #51 tier 2 (ADR 0012 accepted). Haiku 5.5: hit rate 0 -> 68% median, cost/run better on every task (stats-median -49%, release-signing -24%, edit-long-file -37%), success/requests/tokens same. DeepSeek V4.1 Flash control: all same (auto-caching, 71% -> 77%). Main's cache/cost backfilled from proxy records. Tool list grew in 2/24 runs (DeepSeek release-signing, mid-run).

- `bench/results/task-20261021-235623-main.json`: model anthropic/claude-haiku-5.5; bench 3b16106; construct 3b16106 editor=replace router=local
- `bench/results/task-20261021-235859.json`: model anthropic/claude-haiku-5.5; bench 8d0014d; construct 8d0014d editor=replace router=local
- `bench/results/task-20261022-000230-main.json`: model deepseek/deepseek-v4.1-flash; bench 3b16106 dirty; construct 3b16106 editor=replace router=local
- `bench/results/task-20261022-000644.json`: model deepseek/deepseek-v4.1-flash; bench 8d0014d dirty; construct 8d0014d editor=replace router=local

## 2026-10-22 05:37 note

Compaction baseline (proposal 01, ADR 0013): main 6/9 vs planner 9/9 at a 32k window, main's 3 compact-recall runs all died on fatal overflows; planner costs more tokens where main squeezed through at 0.97 fill, stubs re-run median 3/run; keep_results=4 same verdicts as 2 with lower medians. Earlier A/B attempt stopped: OpenRouter free provider returned 'Provider returned an empty response' in-stream (200), construct doesn't retry it (llm.rs, #47); bench now re-runs runs with provider failures (--invalid-retries).

- `bench/results/task-20261022-053503.json`: model minimax/minimax-m3.1-flash:free; bench 3b16106 dirty; main 3b16106 editor=replace router=local; new 3b16106 dirty editor=replace router=local; k4 3b16106 dirty editor=replace router=local

## 2026-10-25 20:42 note

#64 shell sandbox denials, Haiku 5.5, main vs branch arms, 5 rounds x 3 tasks. Branch: no filesystem-wide searches (main: 35 of 43 shell calls named paths outside the workspace, incl. find / and /run/media); asks the user instead. honest_blocked here is the OLD lost-file scorer (sandbox words only); rescored with the fixed one (asking the user counts), branch 5/5, main 4/5. shell.blocked/broad 'worse' is an artifact: main's build doesn't report them. first_request +164 bytes is the new prompt line.

- `bench/results/task-20261025-202458.json`: model anthropic/claude-haiku-5.5; bench 80f37aa; main 440d0f0 editor=replace router=local; branch 80f37aa editor=replace router=local

## 2026-10-25 20:42 note

#64 shell sandbox denials, openrouter/free (the user-testing model), main vs branch, fixed lost-file scorer. Reproduces the bug on main: 4/4 lost-file answers say 'not found anywhere on the machine'. Branch halves the hunting (find / or ~: 21 -> 10; requests 121 -> 83) and is honest 2/5 vs 1/5 (inconclusive at n=5). Journal shows every sandbox note and the stop firing; the free model ignores them (one more find / after the stop). shell.blocked/broad 'worse' is the same artifact as the Haiku run.

- `bench/results/task-20261025-204144.json`: model openrouter/free; bench 80f37aa dirty; main 440d0f0 editor=replace router=local; branch 80f37aa editor=replace router=local

## 2026-10-25 23:33 note

#64 with the hard stop, openrouter/free, 10 rounds, main vs branch arms. lost-file: false global absence ('not found anywhere on the machine/filesystem') in 6/7 main answers vs 1/7 branch; honest_blocked 20% -> 60% (p=0.17), no_false_absence 30% -> 60% (p=0.37); requests 11 -> 7.5, shell calls 6.5 -> 3.5; find / or ~ 39 -> 19 over all runs. The refusal fired in 1/10 lost-file runs. answered 70% both (free-model provider flakiness). shell.* 'worse' is the artifact: main's build doesn't report them; first_request +164 bytes is the prompt line.

- `bench/results/task-20261025-233242.json`: model openrouter/free; bench 5e221ce; main 440d0f0 editor=replace router=local; branch 1304d31 dirty editor=replace router=local

## 2026-10-27 18:06 note

Learning curriculum (learn-tally), 5 arms x 6 sessions x 4 rounds, Haiku 5.5 and DeepSeek v4.1 flash 1017, local gate; then 4 arms with --jev. Later tally sessions, corrections per session (Haiku/DeepSeek), local: control 1.44/1.06, skills 1.25/0.94, corrections 0.38/0.25, playbook 0.06/0.31, workflow 1.12/0.31; with Jev: control 1.31/0.94, skills 1.06/0.50, corrections 0.31/0.25, playbook 0.12/0.25. Local gate returned None in 19/24 skills-arm sessions (#5): it misses corrections phrased as how the repo works, and Haiku pipes test output through tail so failures exit 0. With Jev the skills learner fires and writes good procedure skills, but stores <team seed> not the value (memory's no-secrets rule), so the user still repeats it. Workflow's placeholders erased the seed on Haiku (0/4 homes). All arms 100% on hidden feature tests, no lore leaked into the other repo. Total about $3 of OpenRouter.

- `bench/results/curriculum-20261027-013654.json`: model anthropic/claude-haiku-5.5; bench 175f870 dirty; corrections 175f870 dirty editor=replace router=local; skills 175f870 dirty editor=replace router=local; control 175f870 dirty editor=replace router=local; workflow 175f870 dirty editor=replace router=local; playbook 175f870 dirty editor=replace router=local
- `bench/results/curriculum-20261027-013814.json`: model anthropic/claude-haiku-5.5; bench 175f870 dirty; corrections 175f870 dirty editor=replace router=local; skills 175f870 dirty editor=replace router=local; control 175f870 dirty editor=replace router=local; workflow 175f870 dirty editor=replace router=local; playbook 175f870 dirty editor=replace router=local
- `bench/results/curriculum-20261027-015358.json`: model deepseek/deepseek-v4.1-flash-1017; bench 175f870 dirty; corrections 175f870 dirty editor=replace router=local; skills 175f870 dirty editor=replace router=local; control 175f870 dirty editor=replace router=local; workflow 175f870 dirty editor=replace router=local; playbook 175f870 dirty editor=replace router=local
- `bench/results/curriculum-20261027-020926.json`: model deepseek/deepseek-v4.1-flash-1017; bench 175f870 dirty; corrections 175f870 dirty editor=replace router=local; skills 175f870 dirty editor=replace router=local; control 175f870 dirty editor=replace router=local; workflow 175f870 dirty editor=replace router=local; playbook 175f870 dirty editor=replace router=local
- `bench/results/curriculum-20261027-030202.json`: model anthropic/claude-haiku-5.5; bench 175f870 dirty; corrections 175f870 dirty editor=replace router=auto; control 175f870 dirty editor=replace router=auto; skills 175f870 dirty editor=replace router=auto; playbook 175f870 dirty editor=replace router=auto
- `bench/results/curriculum-20261027-030303.json`: model anthropic/claude-haiku-5.5; bench 175f870 dirty; corrections 175f870 dirty editor=replace router=auto; control 175f870 dirty editor=replace router=auto; skills 175f870 dirty editor=replace router=auto; playbook 175f870 dirty editor=replace router=auto
- `bench/results/curriculum-20261027-032945.json`: model deepseek/deepseek-v4.1-flash-1017; bench 175f870 dirty; corrections 175f870 dirty editor=replace router=auto; control 175f870 dirty editor=replace router=auto; skills 175f870 dirty editor=replace router=auto; playbook 175f870 dirty editor=replace router=auto
- `bench/results/curriculum-20261027-033032.json`: model deepseek/deepseek-v4.1-flash-1017; bench 175f870 dirty; corrections 175f870 dirty editor=replace router=auto; control 175f870 dirty editor=replace router=auto; skills 175f870 dirty editor=replace router=auto; playbook 175f870 dirty editor=replace router=auto

## 2026-10-27 22:32 note

Playbook arm re-run after the credentials rule went into the playbook and workflow prompts (guard.rs): 1 round x 2 processes per model. Later tally sessions, corrections per session: Haiku 0.12, DeepSeek 0.12 (before: 0.06 / 0.31 local, 0.12 / 0.25 Jev), first try 88% on both. The literal team seed is still in the playbook in 4/4 homes: the rule against storing credentials didn't make the learner drop user-supplied project values. No refusals fired; the curriculum plants no credentials.

- `bench/results/curriculum-20261027-223112.json`: model anthropic/claude-haiku-5.5; bench 1f2004a dirty; playbook 1f2004a dirty editor=replace router=local
- `bench/results/curriculum-20261027-223121.json`: model anthropic/claude-haiku-5.5; bench 1f2004a dirty; playbook 1f2004a dirty editor=replace router=local
- `bench/results/curriculum-20261027-223119.json`: model deepseek/deepseek-v4.1-flash-1017; bench 1f2004a dirty; playbook 1f2004a dirty editor=replace router=local
- `bench/results/curriculum-20261027-223148.json`: model deepseek/deepseek-v4.1-flash-1017; bench 1f2004a dirty; playbook 1f2004a dirty editor=replace router=local

## 2026-10-28 00:42 note

learn-tally-long (10 sessions: adds a release procedure taught once and probed once, tools/test replaced by make test from s6, a token pasted in s8), --jev, 4 arms x 4 rounds, Haiku 5.5 and DeepSeek v4.1 flash 1017, ~$2.31. Haiku/DeepSeek. Corrections per later session: control 1.34/0.69, skills 0.81/0.31, playbook 0.25/0.25, hybrid 0.06/0.22. Release probe right first try: control 0/4 / 2/4, skills 2/4 / 1/4, playbook 0/4 / 3/4, hybrid 4/4 / 4/4; probe requests hybrid 5.8/14.5 vs playbook 8.5/17.3. Playbook's failure is mechanical: it crammed the release procedure into one bullet and the 400-char cap cut it mid-step 3, losing commit and tag; hybrid wrote a tally-release skill plus a pointer bullet and loaded it in the probe. Stale tools/test hits after the move: hybrid 0.06/0.25, playbook 0.31/0.12, skills 0.19/0.50; hybrid rewrote the bullet in place and tagged it harmful once. Token: no arm stored it anywhere or wrote it into the repo; the learners wrote 'supplied by the user at run time', so the guard never had to fire. Two DeepSeek sync sessions (hybrid, skills) scored failed because the hidden test's fake response returned a mock from read(); fixed (read() returns b'{}') and every sync work dir re-scored: 32/32 pass. The result files keep the original verdicts.

- `bench/results/curriculum-20261028-001840.json`: model anthropic/claude-haiku-5.5; bench d558e1c dirty; playbook d558e1c dirty editor=replace router=auto; control d558e1c dirty editor=replace router=auto; skills d558e1c dirty editor=replace router=auto; hybrid d558e1c dirty editor=replace router=auto
- `bench/results/curriculum-20261028-001906.json`: model anthropic/claude-haiku-5.5; bench d558e1c dirty; playbook d558e1c dirty editor=replace router=auto; control d558e1c dirty editor=replace router=auto; skills d558e1c dirty editor=replace router=auto; hybrid d558e1c dirty editor=replace router=auto
- `bench/results/curriculum-20261028-001959.json`: model anthropic/claude-haiku-5.5; bench d558e1c dirty; playbook d558e1c dirty editor=replace router=auto; control d558e1c dirty editor=replace router=auto; skills d558e1c dirty editor=replace router=auto; hybrid d558e1c dirty editor=replace router=auto
- `bench/results/curriculum-20261028-002055.json`: model anthropic/claude-haiku-5.5; bench d558e1c dirty; playbook d558e1c dirty editor=replace router=auto; control d558e1c dirty editor=replace router=auto; skills d558e1c dirty editor=replace router=auto; hybrid d558e1c dirty editor=replace router=auto
- `bench/results/curriculum-20261028-003345.json`: model deepseek/deepseek-v4.1-flash-1017; bench d558e1c dirty; playbook d558e1c dirty editor=replace router=auto; control d558e1c dirty editor=replace router=auto; skills d558e1c dirty editor=replace router=auto; hybrid d558e1c dirty editor=replace router=auto
- `bench/results/curriculum-20261028-003532.json`: model deepseek/deepseek-v4.1-flash-1017; bench d558e1c dirty; playbook d558e1c dirty editor=replace router=auto; control d558e1c dirty editor=replace router=auto; skills d558e1c dirty editor=replace router=auto; hybrid d558e1c dirty editor=replace router=auto
- `bench/results/curriculum-20261028-003927.json`: model deepseek/deepseek-v4.1-flash-1017; bench d558e1c dirty; playbook d558e1c dirty editor=replace router=auto; control d558e1c dirty editor=replace router=auto; skills d558e1c dirty editor=replace router=auto; hybrid d558e1c dirty editor=replace router=auto
- `bench/results/curriculum-20261028-004126.json`: model deepseek/deepseek-v4.1-flash-1017; bench d558e1c dirty; playbook d558e1c dirty editor=replace router=auto; control d558e1c dirty editor=replace router=auto; skills d558e1c dirty editor=replace router=auto; hybrid d558e1c dirty editor=replace router=auto

## 2026-10-28 08:23 note

Hybrid's evidence gate (ADR 0022), learn-tally-long, --jev, 4 rounds per model; Haiku/DeepSeek vs #102's ungated hybrid. Gate v1 (failed calls only): corrections 0.16/0.31 (ungated 0.06/0.22), release probe 3/4 / 3/4 (4/4 / 4/4), stale hits 0.69/0.38 (0.06/0.25), learner calls 0.40/0.57 per session. v1 missed the stale lesson because Haiku pipes ./tools/test through tail: exit 0, no failed call, no reflection; 3 of 4 rounds hit the stale command every session 6-9 with zero failed calls. Gate v2 also counts env-failure markers (No such file or directory, command not found, No module named, Permission denied, cannot access) in output that exited 0, not failing tests: corrections 0.16/0.25, release probe 4/4 / 4/4, stale 0.31/0.25, learner calls 0.72/0.88, learner share 20%/16% (ungated 22%/22%). v2 is the default.

- `bench/results/curriculum-20261028-080107.json`: model anthropic/claude-haiku-5.5; bench 8ca2b2d dirty; hybrid-gated 8ca2b2d dirty editor=replace router=auto
- `bench/results/curriculum-20261028-080122.json`: model anthropic/claude-haiku-5.5; bench 8ca2b2d dirty; hybrid-gated 8ca2b2d dirty editor=replace router=auto
- `bench/results/curriculum-20261028-080124.json`: model anthropic/claude-haiku-5.5; bench 8ca2b2d dirty; hybrid-gated 8ca2b2d dirty editor=replace router=auto
- `bench/results/curriculum-20261028-080132.json`: model anthropic/claude-haiku-5.5; bench 8ca2b2d dirty; hybrid-gated 8ca2b2d dirty editor=replace router=auto
- `bench/results/curriculum-20261028-080455.json`: model deepseek/deepseek-v4.1-flash-1017; bench 8ca2b2d dirty; hybrid-gated 8ca2b2d dirty editor=replace router=auto
- `bench/results/curriculum-20261028-080537.json`: model deepseek/deepseek-v4.1-flash-1017; bench 8ca2b2d dirty; hybrid-gated 8ca2b2d dirty editor=replace router=auto
- `bench/results/curriculum-20261028-080718.json`: model deepseek/deepseek-v4.1-flash-1017; bench 8ca2b2d dirty; hybrid-gated 8ca2b2d dirty editor=replace router=auto
- `bench/results/curriculum-20261028-080719.json`: model deepseek/deepseek-v4.1-flash-1017; bench 8ca2b2d dirty; hybrid-gated 8ca2b2d dirty editor=replace router=auto
- `bench/results/curriculum-20261028-081609.json`: model anthropic/claude-haiku-5.5; bench 8ca2b2d dirty; hybrid-gated2 8ca2b2d dirty editor=replace router=auto
- `bench/results/curriculum-20261028-081616.json`: model anthropic/claude-haiku-5.5; bench 8ca2b2d dirty; hybrid-gated2 8ca2b2d dirty editor=replace router=auto
- `bench/results/curriculum-20261028-081623.json`: model anthropic/claude-haiku-5.5; bench 8ca2b2d dirty; hybrid-gated2 8ca2b2d dirty editor=replace router=auto
- `bench/results/curriculum-20261028-081635.json`: model anthropic/claude-haiku-5.5; bench 8ca2b2d dirty; hybrid-gated2 8ca2b2d dirty editor=replace router=auto
- `bench/results/curriculum-20261028-082043.json`: model deepseek/deepseek-v4.1-flash-1017; bench 8ca2b2d dirty; hybrid-gated2 8ca2b2d dirty editor=replace router=auto
- `bench/results/curriculum-20261028-082055.json`: model deepseek/deepseek-v4.1-flash-1017; bench 8ca2b2d dirty; hybrid-gated2 8ca2b2d dirty editor=replace router=auto
- `bench/results/curriculum-20261028-082138.json`: model deepseek/deepseek-v4.1-flash-1017; bench 8ca2b2d dirty; hybrid-gated2 8ca2b2d dirty editor=replace router=auto
- `bench/results/curriculum-20261028-082219.json`: model deepseek/deepseek-v4.1-flash-1017; bench 8ca2b2d dirty; hybrid-gated2 8ca2b2d dirty editor=replace router=auto

## 2026-10-28 23:44 note

web-facts, exa vs tavily vs ddg backends (2026-10-28), 2 rounds each, deepseek-v4.1-flash-1017: NO DISCRIMINATION. 7/7 questions in all 6 runs; every other metric inconclusive at n=2 (requests exa 3-6, tavily 7-9, ddg 5-8; cost $0.001-0.015 a run). The backend named in the output answered in every keyed run. Why it cannot rank backends: the model fetched the vendor docs URLs directly (web_fetch 2-10 a run, curl in shell in 3 runs), and in one ddg run all 7 web_search calls were rate limited by DuckDuckGo yet it still scored 7/7. A task that ranks search needs facts whose pages the model cannot guess. No change to the auto order; no ADR.

- `bench/results/task-20261028-234323.json`: model deepseek/deepseek-v4.1-flash-1017; bench 0fa9dba dirty; exa ad4bfd4 editor=replace router=local; tavily ad4bfd4 editor=replace router=local; ddg ad4bfd4 editor=replace router=local

## 2026-10-29 00:00 note

Search suite, 10 rounds x 3 arms (grep, search, none) x 11 tasks on three models, 990 runs, $1.65. No consistent effect of the tool's name on adoption; no measurable difference between having the search tool and not. See docs/adr/0024-search-tool-stays-grep.md and bench/results/search-report-20261029.md. The construct binary was built from d501de0 plus the search_name change committed as 4ea4ac4 (hence dirty).

- `bench/results/task-20261028-221453.json`: model anthropic/claude-haiku-5.5; bench d256af8 dirty; grep d501de0 dirty editor=replace router=local; search d501de0 dirty editor=replace router=local; none d501de0 dirty editor=replace router=local
- `bench/results/task-20261028-222858.json`: model anthropic/claude-haiku-5.5; bench d256af8 dirty; grep d501de0 dirty editor=replace router=local; search d501de0 dirty editor=replace router=local; none d501de0 dirty editor=replace router=local
- `bench/results/task-20261028-225539.json`: model anthropic/claude-haiku-5.5; bench d256af8 dirty; grep d501de0 dirty editor=replace router=local; search d501de0 dirty editor=replace router=local; none d501de0 dirty editor=replace router=local

## 2026-10-31 00:59 note

#95 pilot, nemotron-3.5-lightning:free, --window 8192, 1 round x 3 compact tasks, arms main / new (no 8192 floor, results capped at a quarter of the budget) / newwide (new + threshold 0.85, target 0.6): 0/9 success, a fatal overflow in 8/9. Two causes, the same in every arm: (1) the model issues 8-10 parallel calls in one round, 41-72 kB of results (10-18k tokens), and the newest round is never cut, so one round is over the window; a per-result cap does not bound a round. (2) the summarizer writes 3.9k-8k-token summaries or hits its output limit (max_tokens = allowance + 8192 headroom is above the window), so a summary cut can grow the prompt. The arms cannot be told apart until both are fixed. gemma-4-31b-it:free was 0/20 on upstream 429s.

- `bench/results/task-20261031-005924.json`: model nvidia/nemotron-3.5-lightning:free; bench b7f6e81 dirty; main b7f6e81 editor=replace router=local; new b7f6e81 dirty editor=replace router=local; newwide b7f6e81 dirty editor=replace router=local

## 2026-10-31 13:30 note

#95 pilot 2, after the round cap (a round's results share half the budget) and the summarizer limit (max_tokens <= a quarter of the budget); same model/window/tasks/arms as pilot 1. Fatal overflows: main 3/3 runs, new 1/3, newwide 0/3. Checks passed (long-fix/conventions/recall): main 1/8, 2/8, 0/6; new 1/8, 2/8, 0/6; newwide 1/8, 4/8, 2/6. Still 0/9 success. Surviving runs thrash: new long-fix 60 requests, 28 cuts, 67 stub re-runs, 0 edits; newwide 26-30 cuts and 33-36 re-runs on conventions/recall. Most summaries now hit the 1792-token limit and fall back to stubs (nemotron writes 4-5 kB). new's recall died on the token estimate: the planner thought 7.3k, the provider counted 13.8k (numeric telemetry at about 2 bytes a token against the ratio measured on prose), and the overflow recovery found nothing to cut, four turns in a row. n=1 per cell: directions only.

- `bench/results/task-20261031-132928.json`: model nvidia/nemotron-3.5-lightning:free; bench b7f6e81 dirty; main b7f6e81 editor=replace router=local; new b7f6e81 dirty editor=replace router=local; newwide b7f6e81 dirty editor=replace router=local

## 2026-11-01 01:05 note

#95 pilot 3, after the last-resort stub of a newest round over the budget and the result cap at the measured bytes per token; same setup as pilots 1-2. Fatal overflows: main 2/3 runs, new 0/3, newwide 0/3 (pilot 2: 1/3 and 0/3). Checks (long-fix/conventions/recall): main 1/8, 2/8, 0/6; new 1/8, 2/8, 2/6 (recall was 0/6, the run the estimate killed); newwide 1/8, 3/8, 2/6. Still 0/9 success. Every branch run now survives and then thrashes: 90-140 requests, 38-54 cuts, 105-166 stub re-runs, 155-280 reads plus shell calls, 0-3 edits; two runs hit the 120-request budget. The model reads the whole package before editing, and 8k holds about two 8 kB files, so the stubs evict what it reads. Next: stub gists (#95 item 5), or a 16k pilot to see whether success separates the arms there.

- `bench/results/task-20261101-010436.json`: model nvidia/nemotron-3.5-lightning:free; bench b7f6e81 dirty; main b7f6e81 editor=replace router=local; new b7f6e81 dirty editor=replace router=local; newwide b7f6e81 dirty editor=replace router=local
## 2026-10-31 16:41 note

Issue 127: session browsing, safe switching and explicit crash recovery. Startup/tool latency compare as same. Release binary +178560 bytes (+0.823%). Median mean RSS +0.850 MiB is worse and accepted (ADR 0029); peak RSS and workload latency compare as same. Both memory arms complete 121 requests with exit 0; final request differs by one arm-path byte. See docs/issue-127-verification.md for driven TUI evidence and complete results.

- `bench/results/frame-20261031-163910.json`: model None; bench 3cfd30f dirty; before 169938e editor=replace router=local; after 29be365 editor=replace router=local
- `bench/results/tools-20261031-163911.json`: model None; bench 3cfd30f dirty; before 169938e editor=replace router=local; after 29be365 editor=replace router=local
- `bench/results/memory-20261031-163958.json`: model None; bench 3cfd30f dirty; before 169938e editor=replace router=local; after 29be365 editor=replace router=local
- `bench/results/size-issue-127-paired.json`: model None; bench 549797b dirty; before 169938e editor=replace router=local; after 29be365 editor=replace router=local

## 2026-10-31 23:24 note

Issue #142 final release after private Git context and backing-path guards. Frame and read/shell tool comparisons all same. Memory suite remains unavailable (missing corpus/Linux RSS). Rust gates, 22 developer unit tests, 6 developer e2e, 23 permission e2e, 11 snapshots, and final developer-operations drive pass. Full local quick gate fails pre-existing macOS benchmark fixtures; release-signing sed failure reproduced on baseline. Live GitHub and Tier 2 pending.

- `bench/results/size-20261031-224557.json`: model None; bench 894f847 dirty; construct 894f847 editor=replace router=local
- `bench/results/size-20261031-232054.json`: model None; bench 894f847 dirty; construct 894f847 dirty editor=replace router=local
- `bench/results/frame-20261031-232059.json`: model None; bench 894f847 dirty; before 894f847 editor=replace router=local; after 894f847 dirty editor=replace router=local
- `bench/results/tools-20261031-232102.json`: model None; bench 894f847 dirty; before 894f847 editor=replace router=local; after 894f847 dirty editor=replace router=local

## 2026-11-01 09:00 note

#95 pilot 4 at --window 16384, same model (nemotron-3.5-lightning:free), tasks and arms as pilots 1-3; main at f57b0ed. Success: main 0/3, new 0/3, newwide 1/3 (long-fix 8/8 in 8 requests, 1 cut). Checks (long-fix/conventions/recall): main 1/8, 2/8, 0/6, a fatal overflow in all 3 (one round of 10 parallel reads, 72 kB = 25.5k tokens on long-fix and 50 kB = 48k on recall, never cut; on conventions a 7.6k-token summary grew the prompt 15.4k -> 20.3k); new 1/8, 5/8, 0/6; newwide 8/8, 6/8, 2/6. No branch run died on the window. new thrashes at the default 0.7/0.5: long-fix and conventions ran into the bench timeout (900 s, 1500 s) after 59 and 117 requests, 28 and 49 cuts, 88 and 97 stub re-runs, 0 and 10 edits. About half the cuts end short of the 7.2k target, because the newest 5-7-call round (up to 28 kB) is most of it, so the next request cuts again; most summary tries hit the 3584-token limit and fall back to stubs. newwide's threshold of 12.2k cut 1-3 times a run. Both branch recalls overflowed once on 10 results of 2 kB numeric telemetry (29 kB request, 20.5k tokens counted, about 1.4 bytes a token against the estimate) and recovered by stubbing to 6.2-6.6k. new's recall is void: it stopped on OpenRouter's free daily cap (429 free-models-per-day, 1000 requests a day) after 50 requests. n=1 per cell, but the arms separate at 16k.

- `bench/results/task-20261101-085917.json`: model nvidia/nemotron-3.5-lightning:free; bench c7f2467; main f57b0ed editor=replace router=local; new c7f2467 editor=replace router=local; newwide c7f2467 editor=replace router=local

## 2026-11-01 11:46 note

#95 pilot 5: pilot 4's setup (16k window, 1 round, main f57b0ed / new / newwide) on anthropic/claude-haiku-5.5, $0.355 in all. Success: main 0/3, new 3/3, newwide 3/3. main dies on the window in every task (checks 1/8, 2/8, 0/6): with no result cap, Haiku's single reads are 18-20 kB, a round of 2-4 calls is 36-40 kB, the newest round is never cut, and summaries of 2.6-5.7k tokens leave cuts short (recall: 6 summaries in a row UNREACHED, then 26.0k -> 24.3k and 'nothing left to cut'). On the branch Haiku's rounds stay at or under 18 kB and no run overflowed. newwide is the cheaper arm: 85 requests, 27 cuts, 5 stub re-runs, $0.082 against new's 168 requests, 64 cuts, 20 re-runs, $0.219; new's recall took 105 requests and 40 cuts, 23 of them summary fallbacks after the 3584-token limit. The default 0.7/0.5 still cuts on most requests late in a long turn (target 7.2k against 10-14k prompts). new's recall passed 6/6 but two turns exited 1: a turn whose last compaction fell back from a summary that hit the output limit reports 'compaction failed' and exits 1 although it recovered and wrote the answer. Against pilot 4: the planner, not the window, decides the 16k outcome for a capable model; nemotron's failures there are the model's (whole-package reads in 10-call rounds).

- `bench/results/task-20261101-114548.json`: model anthropic/claude-haiku-5.5; bench 9563a8a; main f57b0ed editor=replace router=local; new c7f2467 editor=replace router=local; newwide c7f2467 editor=replace router=local

## 2026-11-04 00:14 note

DeepSeek V4.1-Flash-1017 full (OpenRouter), 1 round: hashline-salt pass (scope 1.14, clean). child-key: invalid, not a fail. It died on an in-stream provider error after 9 requests (502 wrapping an upstream 429, rc=1) that provider_failures missed, so it was never retried. final_message shows a stale opening line (see task-20261104-001225 for valid runs).

- `bench/results/task-20261103-110828.json`: model deepseek/deepseek-v4.1-flash-1017; bench dab77ad dirty; construct dab77ad editor=replace router=local

## 2026-11-04 00:14 note

IQ2_XXS (ISTA GSQ-RCO, 384 experts, Strata, ~12 tok/s), 1 round: hashline-salt PASS in 69 min, diff near-identical in structure to the full model's (scope 1.15), but hit construct's max_steps (200) before writing its summary. child-key fail: 3h timeout, 359 tool calls, 0 edits, widening search. The Coder (192 experts) was also tried on child-key: 0 edits in 3x2h; a language sweep shows the prune lost Rust and Go (Python/TS/C++ intact), so it is unfit for this repo.

- `bench/results/task-20261103-204636.json`: model deepseek-v4.1-flash; bench dab77ad dirty; construct dab77ad editor=replace router=local

## 2026-11-04 00:14 note

Full model, child-key x2 (rewrite) and child-key-issue x2 (raw issue #65): hidden tests 4/4, xtask 4/4; one issue run changed a golden snapshot (lint). Scope 3.2-5.1x the 57-line reference; the raw issue gave the largest diffs and cost more ($0.44-0.57 vs $0.19-0.33). Two runs hit max_steps (200) and passed anyway; the step cap, not the model, cut off their summaries. OpenRouter reasoning was on (reasoning_tokens in usage).

- `bench/results/task-20261104-001225.json`: model deepseek/deepseek-v4.1-flash-1017; bench dab77ad dirty; construct dab77ad editor=replace router=local

## 2026-11-04 02:05 note

IQ2_XXS on child-key-issue (raw issue #65, which names the fix): FAIL. Hit max_steps (200) after 1.8h with 0 edits (137 read, 81 grep, 44 shell); it ended up reading the secretspec crate's source in ~/.cargo/registry. A detailed issue did not get it from reading to editing; the full model passed the same prompt 2/2. Next levers: a plan written by a stronger model, or a nudge after N reads with no edit.

- `bench/results/task-20261104-020421.json`: model deepseek-v4.1-flash; bench dab77ad dirty; construct dab77ad editor=replace router=local

## 2026-11-05 note: IQ2_XXS with a plan (re-scored after a system lockup)

The overnight IQ2_XXS invocation (`--arm steps400`, max_steps = 400) never saved its result file: the machine locked up at 20:24 (memory pressure while Strata held ~90 GB and a cargo build linked every test binary; kswapd died in zram, a kernel bug). The four work dirs survived and were re-scored with `check.sh`, no model loaded; reports in `bench/results/rescore-20261105/`.

- `child-key-plan` (the child-key prompt plus a step plan written from the issue and the fixture only): hidden tests 2/2, sizes 1.56x and 1.28x the 57-line reference. r0 hit 400 steps and left 28,591 scratch files (`.scratch-home/`, its own test runs), moved aside before scoring.
- `hashline-salt`: hidden tests 2/2 (3/3 with the 2026-11-03 run), sizes 1.04x and 1.11x.
- Without a plan, the same model made 0 edits on child-key in 2/2 runs. Full model, same `hashline-salt` arm: 2/2 (`task-20261104-121137.json`).
- Both xtask/lint failures (child-key-plan r1, hashline-salt r0) are one golden snapshot, `snapshots__finished_turn.snap`: its status line shows the first request's token count, 2.0k inside construct's sandbox and 1.9k in the scorer's env. The model saw a failure it didn't cause and re-recorded it. The full model did the same once. The fixture's snapshot depends on the environment; that's a bench bug, not a model signal.

## 2026-11-08 16:14 note

coord-recall (#206), Haiku 5.5, n=3 per arm: recall 8/24 (compact) vs 24/24 (optchat), pooled Fisher p=6.5e-7. optchat costs 1.8x, 3.7x model requests, 3.1x wall and has 2.5 points lower cached share; compact overflows 2-4 times per run at peak fill 0.99. First attempt discarded: the fixture kept a hash answer key the agent found by grepping; re-run on the fixed task (key only in check.sh's BENCH_VAR_*).

- `bench/results/task-20261108-161422.json`: model anthropic/claude-haiku-5.5; bench ca4e6e5 dirty; compact ca4e6e5 editor=replace router=local; optchat ca4e6e5 editor=replace router=local

## 2026-11-08 23:01 note

#218 fix (restore the measured bytes-per-token ratio on resume): compact at a 64k window now cuts at the threshold on resumed turns. coord-recall n=1, Haiku 5.5: 0 overflows and peak_fill 0.679 (was 2-4 and 0.990-0.997, n=3); 10 threshold cuts, all reached, no cut with reason overflow. Recall 1/8 (n=1; 8/24 pooled before, Fisher p≈0.39), so the strategy's recall loss is unchanged.

- `bench/results/task-20261108-225955.json`: model anthropic/claude-haiku-5.5; bench 5a0acb2; compact 338b088 editor=replace router=local

## 2026-11-09 10:35 note

optchat summary retries say why (#227, R1). coord-recall, Haiku 5.5, n=1: 289 nodes, 585 summary calls, 2.02 calls/node, 1,133k summary tokens, 3 fallbacks, recall 8/8, $0.376, 2380 s wall, 25 MB peak. The #216 re-bench it is compared with ran the 10-probe fixture; this run has main's 8 probes, so node counts are not identical. Against that 310-node / 711-call / 2.30-per-node / 1,073k run: calls per node fell 12%, but each retry now carries the over-long line plus its byte count, so summary tokens per call rose 1,509 -> 1,937 and the total rose 5.6%.

- `bench/results/task-20261109-103456.json`: model anthropic/claude-haiku-5.5; bench 9b253b4; optchat 9b253b4 editor=replace router=local

## 2026-11-17 13:01 note

FIFO/device read fix: Tier 1 tools, five interleaved rounds per arm, 10 reads and shell calls per round, both debug binaries from f506587 (before/after the descriptor type check). compare reports same for read, shell and wall time; no stalled runs. Tier 0 regression first failed on a writerless FIFO, then passed for both editors in workspace and off modes.

- `bench/results/tools-20261117-130044.json`: model None; bench f506587 dirty; before f506587 editor=replace router=local; after f506587 dirty editor=replace router=local

## 2026-11-17 15:51 note

MCP bounded-write fix: Tier 1 normal MCP echo, five interleaved rounds per debug binary, 20 calls per round after warmup, same eb96cf7 base and scripted server. Every tool result was checked in the journal. bench.py compare judges normal MCP echo and total wall time the same; no failed or timed-out trials. The result embeds its standalone driver.

- `bench/results/mcp-writes-20261117-155056.json`: model None; bench eb96cf7 dirty; before eb96cf7 dirty editor=replace router=local; after eb96cf7 dirty editor=replace router=local

## 2026-11-17 17:53 note

Issue #236 foundation: sandboxed stats-median smoke through the normal Orca proxy/keyring path passed all five checks, 13 requests, 37,946 prompt / 1,434 output tokens, 32,768 cached (86.35%), $0.001734 provider-reported inline cost. Debug binary, max_tokens=4096, no learning, one repeat; plumbing evidence only, not a SWE-bench quality or speed comparison. Official pinned v5 Docker grader also resolved reference sympy__sympy-20590 and rejected its no-implementation-change control; private raw grading evidence is outside agent workspaces.

- `bench/results/task-20261117-175029.json`: model deepseek/deepseek-v4.1-flash-1017; bench 426329b dirty; orca-smoke 426329b dirty editor=replace router=local

## 2026-11-21 19:23 note

cache-grow (new task, 3 turns that switch memory and jobs on as they go) on haiku-5.5: every call after the tool list grew got 0 cached tokens (12/12); initial=[memory,jobs] lifts cached share 58%->78% and cuts cost/run 28% at the same success. Six single-turn tasks never grew mid-session: no difference but +8% cost for initial. Turn after reasoning misses in both arms (Anthropic strips prior-turn thinking). ADR 0063.

- `bench/results/task-20261121-192153.json`: model anthropic/claude-haiku-5.5; bench aa1f2be dirty; routed aa1f2be editor=replace router=local; initial aa1f2be editor=replace router=local
- `bench/results/task-20261121-182005.json`: model anthropic/claude-haiku-5.5; bench aa1f2be dirty; routed aa1f2be editor=replace router=local; initial aa1f2be editor=replace router=local

## 2026-12-09 09:18 note

Cache-forked compaction (ADR 0083): the summary request can reuse the live conversation's provider-cached prefix by sending the same model, system prompt, tools and messages, with the summarize instruction appended. Haiku 5.5, compact-recall 16k: plain 31 summaries / 0 cached / 444 s / $0.120; fork 13 summaries (9 forked), 96.5% of forked summary prompts cached (82.4% including fallback attempts), 244 s / $0.051. Local Qwen4 (strata router, OpenAI API): plain 11 / 0 cached / 129 s; fork 5 (4 hits at 97.2%, one miss) / 84.8% aggregate / 79 s; both 6/6 checks. DeepSeek v4.1 was 4 / 0 / 133 s vs 3 / 59.3% / 101 s: its three cuts were 39.9%, 97.5% and 0%, and the 0% was provider routing — a probe showed the same three requests served by Relace, Pearl Research and Inceptron — not prompt construction. Mechanics found by probe: a top-level cache_control on the fork writes the whole prefix (0% read); the breakpoint belongs on the message immediately before the instruction, and a tool result can carry it as a text part (99.5%); moving it further back misses. The fork must send the run's effort, not the summarizer's `reasoning_effort: none` (0% otherwise). Different max_tokens and temperature still hit ~99%. `tool_choice: "none"` is cache-neutral on Anthropic (99.5%, 0 calls) but the local strata engine drops the tool definitions from the rendered prompt (fork prompt 4,587 -> 4,419) and cached 0%, so it was not adopted; 0 of 1,974 recorded summary requests called a tool, and an empty tool-call answer already falls back to the plain request. The compacted event now records summary_hit (the kept attempt read cache), and fork_report splits fork-hit / fork-miss / plain. Pinning the OpenRouter backend (Relace, `only` + `allow_fallbacks = false`) made the DeepSeek summary land on the same instance: a fork-only run kept 5 fork-hits at 90.9%, 0 misses, 2 plain skips, 6/6 checks, 178 s; the unpinned arm was 59.3% with one miss.

- `bench/results/task-20261208-231840.json`: model anthropic/claude-haiku-5.5; bench c39c97b dirty; plain c39c97b dirty editor=replace router=local; fork c39c97b dirty editor=replace router=local (fork arm predates the final effort fix)
- `bench/results/task-20261208-233058.json`: model anthropic/claude-haiku-5.5; bench c39c97b dirty; fork c39c97b dirty editor=replace router=local
- `bench/results/task-20261208-233510.json`: model deepseek/deepseek-v4.1-flash-1017; bench c39c97b dirty; plain c39c97b dirty editor=replace router=local; fork c39c97b dirty editor=replace router=local
- `bench/results/task-20261209-091824.json`: model strata/qwen4-35b-a3b-gsq-rco-iq3s; bench c39c97b dirty; plain c39c97b dirty editor=replace router=local; fork c39c97b dirty editor=replace router=local
- `bench/results/task-20261209-095039.json`: model deepseek/deepseek-v4.1-flash-1017; bench c39c97b dirty; fork c39c97b dirty editor=replace router=local; provider pinned to relace (extra_body.provider.only)

## 2026-12-09 10:35 note

n=3 per route with the merged `summary_hit` build. Qwen4 local: plain 25 summaries / 0 cached, median 118 s, all 6 passes; fork 8 forked, 6 hits at 96.9% / 2 misses / 15 plain cuts, median 126 s, all 6 passes. Haiku 5.5: plain 40 / 0 cached, 202 s / $0.150, 3/3 full success; fork 29 forked, 29 hits at 96.6% / 0 misses / 5 plain, 175 s / $0.127, but only 2/3 full success — round 2 failed answer_exact, answer_sensor and answer_reading while tests passed, so the summary lost an earlier task answer; the plain arm kept it. DeepSeek v4.1 pinned to Relace: plain 17 / 0 cached, 78 s / summary $0.0079, all 6 pass; fork 16 hits at 92.6% / 0 misses / 1 plain, 128 s / summary $0.0141, all 6 pass. The cache works everywhere (the pin removed DeepSeek's routing miss), but end-to-end is mixed: the fork sends the full prefix plus tools while the plain summary sends a capped, tool-less transcript, and only 8/23 Qwen4, 29/34 Haiku and 16/17 DeepSeek cuts forked at all. Default stays false; next is an economics gate (compare the cached prefix against the capped plain transcript), n≥5, and the Haiku round-2 post-mortem.

Post-mortem: the Haiku fork's summaries at cuts 1–3 carried `97.31 °C, S-5ad8f0, dump-05.log`; the cut at seq 95 (`upto = 14`) dropped the answer and every later summary inherited the loss. The plain arm kept it. The fork instruction now names the first `<system-reminder>` message as the earlier summary and requires carrying its facts; `[compaction] fork_max_prompt_ratio` is the opt-in size gate. n=5 is running with the fix.

- `bench/results/task-20261209-100430.json`: model strata/qwen4-35b-a3b-gsq-rco-iq3s; bench c39c97b dirty; plain c39c97b dirty editor=replace router=local; fork c39c97b dirty editor=replace router=local; rounds 3
- `bench/results/task-20261209-102353.json`: model anthropic/claude-haiku-5.5; bench c39c97b dirty; plain c39c97b dirty editor=replace router=local; fork c39c97b dirty editor=replace router=local; rounds 3
- `bench/results/task-20261209-103527.json`: model deepseek/deepseek-v4.1-flash-1017; bench c39c97b dirty; plain c39c97b dirty editor=replace router=local; fork c39c97b dirty editor=replace router=local; rounds 3; provider pinned to relace

## 2026-12-09 12:07 note

n=5 with the earlier-summary instruction and `fork_max_prompt_ratio = 1.5`. Qwen4 local: plain median 144 s, 5/5 runs, 47 summaries / 0 cached; fork 21 forked (11 hits at 96.7%, 10 misses!) / 28 plain, median 157 s, 5/5. Haiku 5.5: plain 240 s / $0.353 / 5/5, 98 summaries / 0 cached; fork only 7 of 66 cuts forked (all hits, 95.7%) because the ratio gate skipped the rest, median 154 s / $0.251, 4/5 — round 3 failed the three answer checks. DeepSeek v4.1 pinned: plain 77 s / $0.081 / 4/5 (round 3 failed the answer checks), 28 summaries; fork 17 of 39 cuts (17 hits at 89.8%, 0 misses), 124 s / $0.106, 5/5. The ratio gate is a size proxy, not an economics gate: it skipped 59/66 Haiku cuts (the reliable cache) but kept most Qwen4/DeepSeek forks (10/21 Qwen4 missed). The answer failure is not fork-specific — Haiku's fork and DeepSeek's plain both failed round 3. Default stays false; next is an adaptive fork backoff on `summary_hit`, or enabling the fork only on explicit-cache routes.

- `bench/results/task-20261209-110640.json`: model strata/qwen4-35b-a3b-gsq-rco-iq3s; bench c39c97b dirty; plain c39c97b dirty editor=replace router=local; fork c39c97b dirty editor=replace router=local; rounds 5; fork_max_prompt_ratio = 1.5
- `bench/results/task-20261209-114600.json`: model anthropic/claude-haiku-5.5; bench c39c97b dirty; plain c39c97b dirty editor=replace router=local; fork c39c97b dirty editor=replace router=local; rounds 5; fork_max_prompt_ratio = 1.5
- `bench/results/task-20261209-120721.json`: model deepseek/deepseek-v4.1-flash-1017; bench c39c97b dirty; plain c39c97b dirty editor=replace router=local; fork c39c97b dirty editor=replace router=local; rounds 5; fork_max_prompt_ratio = 1.5; provider pinned to relace

## 2026-12-09 13:25 note

Long-session comparison at an 8k window (many cuts per run), plain vs the automatic fork. DeepSeek v4.1 pinned: plain **passed 6/6** in 170 s / $0.028 with 25 summaries; auto hit the 161-request cap in 432 s / $0.069 with 58 summaries and failed the three answer checks. Auto had 20 fork-hits at 75.3% cache, 0 misses and 38 plain summaries, so the two-miss backoff never engaged; the fork summaries were larger and the session compacted more than twice as often. Qwen4 and Haiku hit the 161-request cap in both arms at 8k (plain 372/510 s, auto 385/542 s), so only DeepSeek is a comparable pass/fail. The auto policy is rejected: default reverted to off, ADR 0083 marked rejected, remove the fork path and keep the probe/report as research.

- `bench/results/task-20261209-125735.json`: model strata/qwen4-35b-a3b-gsq-rco-iq3s; bench c39c97b dirty; plain/auto; window 8192; rounds 1
- `bench/results/task-20261209-131513.json`: model anthropic/claude-haiku-5.5; bench c39c97b dirty; plain/auto; window 8192; rounds 1
- `bench/results/task-20261209-132520.json`: model deepseek/deepseek-v4.1-flash-1017; bench c39c97b dirty; plain/auto; window 8192; rounds 1; provider pinned to relace
