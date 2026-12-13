"""Compaction as seen on the wire, for any harness.

`compaction.py` reads construct's journal, so pi, Oh My Pi and opencode get no
scorecard there. This reads only the recording proxy's request log, which
every harness goes through, so the same numbers exist for all of them:

- a cut is a prompt that shrinks sharply between consecutive agent requests
  of one conversation (same system prompt size), the trace any compaction or
  tool-output pruning leaves;
- an overflow is a request the proxy refused under `--window`, or a provider
  "too long" error; a run whose last agent request was one ended on it (it may still
  have finished the work first);
- a re-read is a read-like tool call (same name and arguments, from
  `prev_calls`) made again after a cut had happened since its first use: the
  agent fetching something compaction took away;
- side requests (no tools: summaries, titles) are the cost of compacting.

Heuristic by nature: a harness that rewrites its history without shrinking it
shows no cut, and a subagent sharing the main system prompt could look like
one. Treat the numbers as comparisons between windows of the same harness.

    python3 bench/wire_compaction.py bench/results/task-....json [--window N] [--side NAME]
"""

import json
import sys
from pathlib import Path

# A cut: the prompt fell by at least this fraction, from at least FLOOR tokens.
DROP = 0.25
FLOOR = 4096
OVERFLOW = ("context_length_exceeded", "maximum context length", "too long", "exceeds the context window", "no room to answer")
# Calls that only fetch something the model has seen before. bash is left out:
# a re-run test is work, and `cat` through bash can't be told from it.
READ_TOOLS = {"read", "read_file", "view", "grep", "glob", "find", "list", "ls", "search"}


def is_side(r: dict) -> bool:
    """bench.is_side, repeated so this module stands alone."""
    if r.get("side"):
        return True
    return "n_tools" in r and not r["n_tools"]


def prompt_of(r: dict) -> int:
    return ((r.get("usage") or {}).get("prompt_tokens")) or 0


def answered(r: dict) -> bool:
    return not r.get("window_rejected") and (r.get("status") or 200) == 200 and prompt_of(r) > 0


def overflowed(r: dict) -> bool:
    return bool(r.get("window_rejected")) or any(k in str(r.get("error") or "").lower() for k in OVERFLOW)


def cuts(recs: list) -> list:
    """Indexes into `recs` of the agent requests that came after a cut."""
    last = {}  # system_chars -> prompt tokens of that conversation's previous answered request
    out = []
    for i, r in enumerate(recs):
        if is_side(r) or not answered(r):
            continue
        key = r.get("system_chars")
        p = prompt_of(r)
        prev = last.get(key)
        if prev is not None and prev >= FLOOR and p <= prev * (1 - DROP):
            out.append(i)
        last[key] = p
    return out


def rereads(recs: list, cut_at: list):
    """(repeats, after_cut) of read-like calls; None when the proxy predates
    `prev_calls`. A call in request i's `prev_calls` was made from request
    i-1's context, so only cuts before i count against it."""
    if not any("prev_calls" in r for r in recs):
        return None
    seen, repeats, after, n_cut, k = {}, 0, 0, 0, 0
    prev_key = None
    for i, r in enumerate(recs):
        while k < len(cut_at) and cut_at[k] < i:
            n_cut, k = n_cut + 1, k + 1
        if is_side(r):
            continue
        sigs = r.get("prev_calls") or []
        key = (r.get("system_chars"), r.get("n_messages"), tuple(sigs))
        if key == prev_key:  # a retried request carries the same reply again
            continue
        prev_key = key
        for s in sigs:
            if s.split(":", 1)[0].lower() not in READ_TOOLS:
                continue
            if s in seen:
                if n_cut > seen[s]:
                    after += 1
                else:
                    repeats += 1
            seen[s] = n_cut
    return repeats, after


def metrics(recs: list, window) -> dict:
    agent = [r for r in recs if not is_side(r)]
    ok = [r for r in agent if answered(r)]
    side = [r for r in recs if is_side(r)]
    cut_at = cuts(recs)
    after_cut = []
    for i in cut_at:
        r = recs[i]
        after_cut.append((((r.get("usage") or {}).get("prompt_tokens_details") or {}).get("cached_tokens") or 0) / prompt_of(r))
    peak = max((prompt_of(r) for r in ok), default=0)
    rr = rereads(recs, cut_at)
    return {
        "cuts": len(cut_at),
        "overflows": sum(overflowed(r) for r in agent),
        "ended_on_overflow": bool(agent) and overflowed(agent[-1]),
        "peak_prompt": peak,
        "peak_fill": peak / window if window else None,
        "side_requests": len(side),
        "side_tokens": sum(prompt_of(r) + ((r.get("usage") or {}).get("completion_tokens") or 0) for r in side),
        "side_s": sum(max(0.0, (r.get("t_end") or 0) - (r.get("t_arrive") or 0)) for r in side) / 1000,
        "cache_hit_after_cut": sum(after_cut) / len(after_cut) if after_cut else None,
        "read_repeats": rr[0] if rr else None,
        "rereads_after_cut": rr[1] if rr else None,
    }


def line(m: dict) -> str:
    fill = f"{m['peak_fill']:.2f}" if m["peak_fill"] is not None else "-"
    rr = f"{m['rereads_after_cut']}" if m["rereads_after_cut"] is not None else "-"
    return (
        f"wire: cuts={m['cuts']} overflows={m['overflows']}{' ENDED-ON-OVERFLOW' if m['ended_on_overflow'] else ''} "
        f"peak={m['peak_prompt'] // 1000}k fill={fill} rereads={rr} side={m['side_requests']}/{m['side_tokens'] // 1000}k"
    )


def main(argv):
    if not argv:
        sys.exit(__doc__)
    data = json.loads(Path(argv[0]).read_text())
    window = int(argv[argv.index("--window") + 1]) if "--window" in argv else data.get("window")
    only = argv[argv.index("--side") + 1] if "--side" in argv else None
    for side, runs in (data.get("raw") or {}).items():
        if only and side != only:
            continue
        for r in runs:
            m = r.get("wire") or metrics(r.get("records") or [], window)
            print(f"{side:12} {r['task']:28} {'PASS' if r.get('success') else 'fail'} {line(m)}")


if __name__ == "__main__":
    main(sys.argv[1:])
