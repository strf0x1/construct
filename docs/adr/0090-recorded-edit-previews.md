# 0090 — Keep numbered edit previews with the recorded tool result

Accepted on 2026-12-14 for [issue #521](https://github.com/strf0x1/construct/issues/521).

## Context

An edit can move lines in several parts of a file. The compact patch the model
receives omits offsets, keeps one line of context and limits the number of
hunks. A later read of the file could reflect another edit or a different
checkout. The TUI needs to show where each change happened, including on
session resume.

## Decision

Use the edit's existing line diff to produce two views. Keep the compact
summary for model requests and code mode. Store a redacted unified patch
with three lines of context and full addition and removal counts in
`ToolEnd.data`. Stop the preview after 400 source rows or 32 KiB of patch
text, mark the cut and keep counting. Older journal rows remain readable
without invented line numbers.

Render the same hunks in the transcript and inspector. Removals use the old
file's line numbers. Other lines use the new file's numbers. A finished edit
folds into a single header after its brief highlight. Only changes get a
background tint. Keeping the gutter open saves two rows per edit compared
with the rounded frame tried in the prototype.

## Consequences

Journal entries can grow by a bounded preview per edit. The TUI never
reopens a file to display a patch. Syntax coloring works a line at a time,
so multiline constructs may lose context.

Clickable edit controls need terminal mouse reporting. Request button and
wheel events while those controls are visible, release them for modal views
and on exit, and keep the keyboard paths. `CONSTRUCT_EDIT_MOUSE=off` preserves
native selection. `CONSTRUCT_CODE_BG=off` keeps the terminal background.

## Evidence

In the `edits-576da82` drive, `edit-view` verified individual and combined
disclosure, inspector output, both file writes and the recorded previews.
`diff-compact-motion` verified the highlight and fold. The `inspector` end-to-end
tests exercise disjoint edits, changes to the file after the call,
redaction of surrounding lines and the light-background fallback.

### Tier 1 overhead

Local mock runs compared `776ec3b` with `576da82`. The second run overlapped
Cargo tests. The memory suite used one measured round per binary, with macOS
`ps` sampling process-tree RSS in place of Linux `/proc`. Its verdict is
inconclusive. Both rounds used the OpenCode core corpus at `977f5c6`.
The installed binary grew from 10,499,696 to 10,516,272 bytes. The size
suite has no automatic comparison metrics.

The local manifests under `bench/results/` are listed below.

| Suite | Before | After |
| --- | --- | --- |
| size | `size-20261214-143950.json` | `size-20261214-145039.json` |
| frame | `frame-20261214-143953.json` | `frame-20261214-145042.json` |
| tools | `tools-20261214-144158.json` | `tools-20261214-145247.json` |
| memory | `memory-20261214-144358.json` | `memory-20261214-145344.json` |

The following rows come from `bench.py compare`.

| Metric | Before | After | Delta | Verdict |
| --- | --- | --- | --- | --- |
| first_frame_ms | 5.35 [5.04–5.74] (n=5) | 5.96 [5.6–6.62] (n=5) | 0.609 | same |
| first_output_ms | 4.69 [4.39–5.1] (n=5) | 5.31 [4.95–5.95] (n=5) | 0.614 | same |
| ready_ms | 5.49 [5.18–5.88] (n=5) | 6.1 [5.74–6.76] (n=5) | 0.611 | same |
| read | 2.1 [1.75–3.23] (n=75) | 2.09 [1.81–3.2] (n=75) | -0.00513 | same |
| shell | 15.3 [13.7–20.1] (n=75) | 15.6 [14.6–20] (n=75) | 0.35 | same |
| wall | 0.337 [0.294–0.467] (n=5) | 0.333 [0.316–0.508] (n=5) | -0.00392 | same |
| last_req_kb | 83.3 [83.3–83.3] (n=1) | 83.2 [83.2–83.2] (n=1) | -0.0156 | inconclusive |
| mean_mb | 326 [326–326] (n=1) | 328 [328–328] (n=1) | 2.02 | inconclusive |
| peak_mb | 638 [638–638] (n=1) | 637 [637–637] (n=1) | -1.88 | inconclusive |
| rc | 0 [0–0] (n=1) | 0 [0–0] (n=1) | 0 | inconclusive |
| requests | 121 [121–121] (n=1) | 121 [121–121] (n=1) | 0 | inconclusive |
| wall_s | 8.57 [8.57–8.57] (n=1) | 7.98 [7.98–7.98] (n=1) | -0.592 | inconclusive |
