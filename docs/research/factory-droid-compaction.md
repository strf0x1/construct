# Factory / Droid compaction against ours

Read 2026-12-15.

**Source availability:** Droid (`droid` / `@factory/cli`) is **closed source**, not open source (same as noted in `docs/research/codemode-other-harnesses.md`). The public `Factory-AI/factory` GitHub repository holds Factory's MDX documentation and changelogs; `Factory-AI/droid-sdk-typescript` and `Factory-AI/droid-sdk-python` are thin SDK wrappers around the proprietary CLI/daemon. We therefore cannot inspect Droid's internal summarizer implementation or verbatim prompt text. Everything below is traced directly to Factory's primary engineering posts, official documentation, release notes, and SDK reference.

## Primary sources

1. Theo Luan, [Compressing Context](https://factory.com/news/compressing-context) (2025-07-21), including the procedure diagram (`/static/steps-12b7b4.png`).
2. Factory Research, [Evaluating Context Compression for AI Agents](https://factory.com/news/evaluating-compression) (2025-12-16) and its docs summary [`docs/guides/power-user/evaluating-context-compression.mdx`](https://github.com/Factory-AI/factory/blob/main/docs/guides/power-user/evaluating-context-compression.mdx).
3. Factory, [Context compaction must preserve the next step](https://factory.com/articles/coding-agent-context-compaction) (2026-09-24).
4. Factory Research, [Droid 1.0: Building a Frontier Harness](https://factory.com/news/frontier-harness) (2026-10-29).
5. Factory docs & SDK: [`docs/cli/configuration/settings.mdx`](https://github.com/Factory-AI/factory/blob/main/docs/cli/configuration/settings.mdx), [`docs/reference/hooks-reference.mdx`](https://github.com/Factory-AI/factory/blob/main/docs/reference/hooks-reference.mdx), [`docs/reference/cli-reference.mdx`](https://github.com/Factory-AI/factory/blob/main/docs/reference/cli-reference.mdx), [`docs/changelog/release-notes.mdx`](https://github.com/Factory-AI/factory/blob/main/docs/changelog/release-notes.mdx), and [`droid-sdk-typescript/docs/typescript-sdk-reference.md`](https://github.com/Factory-AI/droid-sdk-typescript/blob/main/docs/typescript-sdk-reference.md).

## 1. How Factory's anchored iterative summarization works across multiple rounds

From *Compressing Context* (2025-07-21) and its procedure figure (`/static/steps-12b7b4.png`):

- **State representation:** A conversation is an ordered message sequence $[m_1, \dots, m_n]$. Persisted summaries $S_{a_k}$ are attached ("anchored") to specific anchor messages $m_{a_k}$ ($a_k \le n$).
- **Live context sent to inference:**
  $$C_n = S_{a_k} + [m_{a_k+1}, m_{a_k+2}, \dots, m_n]$$
  (or $[m_1, \dots, m_n]$ before the first compaction).
- **Two thresholds (fill line vs. drain line):**
  - $T_{\max}$ (*fill line* / pre-threshold): trigger compression when $|C_n| > T_{\max}$.
  - $T_{\text{retained}}$ (*drain line* / post-threshold, $< T_{\max}$): max tokens kept after compression.
  - $T_{\text{summary}}$: max token size enforced for any summary $S$.
- **Exact multi-round procedure when $|C_n| > T_{\max}$:**
  1. Find the longest recent suffix $[m_j, \dots, m_n]$ fitting within $T_{\text{retained}} - T_{\text{summary}}$ tokens. Mark $m_{j-1}$ as the new anchor $m_{a_{k+1}}$.
  2. Summarize **only the newly dropped span**, not the full conversation prefix:
     - First compression (no prior anchor): $S_{a_1} = \text{summarize}([m_1, \dots, m_{a_1}])$
     - Subsequent compressions ($k \ge 1$): $S_{a_{k+1}} = \text{update}(S_{a_k}, [m_{a_k+1}, \dots, m_{a_{k+1}}])$
  3. Set inference context to $C_n = S_{a_{k+1}} + [m_{a_{k+1}+1}, \dots, m_n]$.
  4. Persist $S_{a_{k+1}}$ on $m_{a_{k+1}}$ for future turns and future compactions.

**Why the gap $(T_{\max} - T_{\text{retained}})$ matters:** Factory explicitly frames this as a cache-vs-retention tradeoff. A narrow gap ($T_{\text{retained}} \approx T_{\max}$) triggers frequent compactions, extra summarizer calls, and repeated prompt-cache invalidation. A wide gap ($T_{\text{retained}} \ll T_{\max}$) cuts cache churn but risks evicting active working state, forcing re-reads ("optimize tokens per task, not tokens per request").

## 2. Structured state and why it beat flat / regenerated summaries

Across *Compressing Context* (2025-07-21), *Evaluating Context Compression* (2025-12-16), and *Context compaction must preserve the next step* (2026-09-24), Factory specifies explicit mandatory sections that act as a checklist so the summarizer cannot silently drop low-entropy technical details (paths, error codes, rejected options):

- **Session Intent:** original user goal, stated requirements/constraints, ideal outcome.
- **High-Level Play-by-Play** (noted in the July 2025 post): condensed chronological sequence of actions and user clarifications.
- **File Modifications / Artifact Trail:** files created, modified, or deleted, key changes, and test/check pass-fail results.
- **Decisions Made:** rationale behind choices and **explicitly rejected approaches** (including reviewer corrections that must **replace** stale decisions rather than coexist ambiguously beside them).
- **Next Steps / Pending Tasks** and **Breadcrumbs:** exact file paths, function names, and identifiers needed to re-query truncated outputs.

### Study results (36,611 messages, blinded GPT-5.2 judge, 0–5 scale)

| Method | Token removal | Overall | Accuracy | Context | Artifact | Complete | Continuity | Instruction |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Factory (anchored iterative structured) | 98.6% | **3.70** | **4.04** | **4.01** | **2.45** | **4.44** | **3.80** | **4.99** |
| Anthropic (Claude SDK structured, regenerated) | 98.7% | 3.44 | 3.74 | 3.56 | 2.33 | 4.37 | 3.67 | 4.95 |
| OpenAI (`/responses/compact`, opaque) | 99.3% | 3.35 | 3.43 | 3.64 | 2.19 | 4.37 | 3.77 | 4.92 |

Two critical nuances from the study itself:

1. **Incremental merge vs. full regeneration:** Anthropic's Claude SDK *also* used structured summaries (7–12k chars with sections for analysis, files, pending tasks, and current state). Factory attributes its +0.45 edge on Context Awareness (4.01 vs 3.56) and +0.30 on Accuracy (4.04 vs 3.74) specifically to **merging the newly dropped span into a persistent summary** rather than regenerating the whole summary from scratch on every compaction cycle.
2. **Artifact tracking failed across *all* methods (2.19–2.45 / 5):** Even Factory's dedicated file section only reached **2.45/5**. Both the Dec 2025 study and the Sep 2026 follow-up conclude that LLM summarization alone cannot reliably track complete file state over long sessions; Factory explicitly recommends a **separate programmatic artifact index / scaffolding state** and reconciling against the real working tree, patch, and test output before resuming consequential edits.

## 3. Production evolution in Droid (2025–2026)

What Factory's docs, SDK, and release notes reveal about operating this in production:

- **Summary budget doubled from 8k to 16k tokens (Droid 1.0, Oct 2026):** *"Dropping the task most often happens when a long conversation is summarized. These compaction summaries now have room for 16,000 tokens, up from 8,000, because by our estimate a third or more were filling the old limit."*
- **In-place compaction vs. clean handoff:** In `@factory/droid-sdk`, `session.compact()` compacts **in place** (preserving session ID and handle, returning `removedCount`), while `session.handoff()` (and CLI `/compress [prompt]`, plus spec-approval handoff) creates a **new session seeded with the summary**.
- **Absolute per-model thresholds & configurable summarizer model:** `settings.mdx` exposes `compactionTokenLimit`, `compactionTokenLimitPerModel` (`{ "<modelId>": number }`), and `compactionModelMode` (`"same"` default, including BYOK, or a specific `<modelId>`).
- **Lifecycle hooks around compaction:** `PreCompact` (`trigger: "manual" | "auto"`, `custom_instructions`, `transcript_path`; can block compaction) and `SessionStart` with matcher `compact` (runs after auto or manual compaction so external state can be re-injected).
- **Hard-won failure modes visible in `release-notes.mdx`:**
  - *Skills preserved after compaction* (Mar 17, 2026): invoked skills had to be explicitly carried across cuts rather than trusted to prose.
  - *Spec edits & reviewer comments preserved during handoff* (Apr 2026): human edits/comments were getting dropped on handoff.
  - *Retry without tool results* (Oct 2025) and *graceful fallback when a model declines to summarize* (Jun 9, 2026).
  - *Queued messages during `/compress`* (May 11, 2026) and *summaries across working-directory changes* (Jun 18, 2026).
  - *Prompt-cache hygiene (Droid 1.0):* 98.6% of requests strictly append-only (98% median per-request cache reuse, 91.5% token-weighted), appending dynamically loaded tools at the end of the request instead of mutating the top tool list.

## 4. Comparison with construct today

Against `crates/construct-core/src/compact/` (`mod.rs`, `summary.rs`, `digest.rs`), `crates/construct-core/src/context/compact.rs`, ADR 0013, ADR 0089, and Proposal 08:

| Dimension | Factory / Droid (published) | construct today | Gap / design implication |
|---|---|---|---|
| Trigger & drain | $T_{\max} \to T_{\text{retained}}$, absolute per-model token limits | `threshold = 0.7` -> `target = 0.5` of budget (Proposal 08 Step 3 considers `0.80–0.85 -> 0.40–0.45` + absolute cap) | Add optional absolute token cap so 1M-window models don't wait until 700k–850k tokens |
| Pre-summary tier | Large tool results kept in files (Droid 1.0); retry without tool results on overflow | `Mode::Elide` stubs old tool results first, then `Mode::Summarize`, then deterministic `digest_cut` fallback | Construct's 3-tier ladder is already well-structured (Proposal 08 Step 3 notes skipping elide when it won't meaningfully defer a summary) |
| Structured sections | Intent, Play-by-Play, Artifact Trail, Decisions (+ rejected), Next Steps, Breadcrumbs | `## Goal`, `## Progress`, `## Facts`, `## Open`, `## Next` (`compact/summary.rs`) | Missing explicit **Decisions / Rejected approaches** section and **supersession rule** (note: `context/optchat/summary.rs` already has *"When a later decision replaces an earlier one, keep the later and say it replaced the earlier"*, while `compact/summary.rs` does not) |
| Multi-round update | `update(S_ak, newly_dropped_span)` anchored at $m_{a_k}$ | Cold mode feeds `EARLIER SUMMARY:` + `msgs[2..upto]`; **warm fork** (ADR 0089) sends full live `self.messages[..]` to reuse KV cache | Warm fork wins on KV-cache hits (95–99%), but re-reads prior summary + dropped span + kept tail every time; multi-round drift/duplication across 3+ warm forks needs explicit section-preserving update instructions and testing |
| Pinned user intent | Session Intent section + spec/comment preservation on handoff | `pinned_request()` pins **only the single latest** non-reminder `user` message verbatim | **Major multi-turn vulnerability:** in a multi-turn session where turn 1 gives the full spec/constraints and turn 12 says `"proceed"` or `"check CI"`, turn 1 is evicted from the verbatim pin and replaced by `"proceed"` |
| Artifact trail | LLM summary alone scored **2.45/5**; Factory recommends external/programmatic state + repo reconciliation | `compact/digest.rs` **already extracts** files edited, files read, and commands + exit codes deterministically from tool calls — but only runs as a fallback when summarization fails | **Highest-leverage win:** maintain a deterministic, append-merged artifact ledger across cuts and attach it mechanically alongside the LLM summary so file paths and command outcomes never decay across compaction rounds |
| Summary token cap | Raised 8k -> 16k tokens in Droid 1.0 (1/3+ hit 8k) | `allowance(budget) = (budget / 10).min(4000)` (~3k words) | Keep tight proportional cap on small windows (8k–32k) to prevent ADR 0089's summary spiral, but reconsider the 4,000-token hard ceiling for 200k–1M windows |
| Non-message state | Skills preserved across compaction (Mar 2026); `SessionStart[compact]` hook | Journal replays cuts (`compact::apply`), tool groups stay in session state | Audit loaded skills, active background jobs/watchers, and mid-session user corrections so they survive compaction without relying on summary prose |

## 5. High-leverage experiments for construct

If planning a structured-pinning / multi-round compaction upgrade for construct:

1. **Separate immutable/pinned intent from rolling narrative:** Stop overwriting `pinned_request` with short follow-up turns (`"yes"`, `"fix the lint"`). Either pin the original task prompt + an explicit structured **Constraints / Corrections** block (with supersession semantics) or maintain a dedicated pinned-intent ledger that survives across every compaction round.
2. **Promote `compact/digest.rs` from fallback-only to a persistent mechanical Artifact Trail:** Incrementally merge edited files, read files, and key commands/exit statuses across every cut outside the LLM summary (bounded and deduplicated, optionally reconciled with `git status` / diff state). Directly solves Factory's 2.45/5 failure mode without spending LLM output tokens copying file paths.
3. **Add `Decisions & Rejected Approaches` + explicit supersession rules to `SUMMARY_SYSTEM` / `fork_instruction`:** Port `optchat/summary.rs`'s replacement rule into `compact/summary.rs` and explicitly instruct incremental section updates when an earlier `<system-reminder>` summary is present.
4. **Multi-round probe eval (`bench/tasks/`):** Mirror Factory's 4-probe methodology (Recall, Artifact, Continuation, Decision) *including a mid-session user correction after round 1 of compaction* across 3–5 consecutive compactions, comparing current `compact` vs. structured-pinned + mechanical artifact trail under both cold and warm-fork modes.
