"""Summarizer cache reuse from a bench run's journals, per arm and outcome.

Compaction forks send the summary request on the conversation's own prefix, so
the provider serves it from cache; the plain request shares nothing. The
`compacted` event records the summarizer's own usage (`summary_prompt`,
`summary_cached`), whether the kept summary came from a fork (`summary_fork`),
and whether that kept attempt actually read cache (`summary_hit`).

    python3 bench/fork_report.py bench/results/journals/task-20261208-...
    python3 bench/fork_report.py --latest          # newest run under results/
    python3 bench/fork_report.py <run> --json

A run dir holds one subdirectory per arm, each with `projects/*/journal.sqlite`.
`--latest` picks the newest `task-*` (or `curve-*`) run; a bare home with
`projects/` is read as one arm named after the directory.

Rows: `fork-hit` kept a forked summary that read cache; `fork-miss` kept a
forked summary with no cache read; `plain` kept a fallback (its
`summary_cached` total may still include an earlier fork attempt, so its share
is not a cache-reuse figure). `total` is the old per-arm aggregate.
"""

import argparse
import json
import sqlite3
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
JOURNALS = ROOT / "bench" / "results" / "journals"
KINDS = ("fork-hit", "fork-miss", "plain", "total")


def compacted(path: Path) -> list[dict]:
    """Every `compacted` event payload in one journal, in order."""
    db = sqlite3.connect(f"file:{path}?mode=ro", uri=True)
    try:
        rows = db.execute("SELECT payload FROM events WHERE type = 'compacted' ORDER BY seq").fetchall()
    finally:
        db.close()
    out = []
    for (payload,) in rows:
        try:
            out.append(json.loads(payload))
        except ValueError:
            continue
    return out


def kind(s: dict) -> str:
    """Which attempt produced the kept summary. Old journals lack summary_hit."""
    if not s.get("summary_fork"):
        return "plain"
    hit = s.get("summary_hit")
    if hit is None:
        hit = int(s.get("summary_cached") or 0) > 0
    return "fork-hit" if hit else "fork-miss"


def homes(run: Path) -> dict[str, list[Path]]:
    """Arm name -> its journal files. A single home is one arm."""
    if (run / "projects").is_dir():
        return {run.name: sorted(run.glob("projects/*/journal.sqlite"))}
    arms = {}
    for arm in sorted(p for p in run.iterdir() if p.is_dir()):
        files = sorted(arm.glob("projects/*/journal.sqlite"))
        if files:
            arms[arm.name] = files
    return arms


def summarize(run: Path) -> dict:
    rows = []
    for arm, files in homes(run).items():
        summaries = [c for f in files for c in compacted(f) if c.get("mode") == "summarize"]
        for want in KINDS:
            sample = summaries if want == "total" else [s for s in summaries if kind(s) == want]
            prompt = sum(int(s.get("summary_prompt") or 0) for s in sample)
            cached = sum(int(s.get("summary_cached") or 0) for s in sample)
            rows.append(
                {
                    "arm": arm,
                    "kind": want,
                    "summaries": len(sample),
                    "prompt_tokens": prompt,
                    "cached_tokens": cached,
                    "cached_share": (cached / prompt) if prompt else None,
                    "summary_cost_usd": sum(float(s.get("summary_cost") or 0.0) for s in sample),
                }
            )
    return {"run": str(run), "arms": rows}


def show(report: dict) -> None:
    print(f"run: {report['run']}")
    if not report["arms"]:
        print("  no journals with compacted events")
        return
    print(
        f"\n{'arm':<22} {'kind':<10} {'summaries':>9} {'prompt':>10} "
        f"{'cached':>10} {'share':>7} {'$':>8}"
    )
    for r in report["arms"]:
        share = "-" if r["cached_share"] is None else f"{r['cached_share'] * 100:.1f}%"
        print(
            f"{r['arm']:<22} {r['kind']:<10} {r['summaries']:>9} "
            f"{r['prompt_tokens']:>10,} {r['cached_tokens']:>10,} {share:>7} "
            f"{r['summary_cost_usd']:>8.4f}"
        )
    print("\nshare = summary_cached / summary_prompt within the row.")
    print("fork-hit is the clean reuse figure; fork-miss was kept but read no cache.")
    print("A plain row's cached total may include an earlier fork attempt; summary_hit describes the kept one.")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("run", nargs="?", type=Path, help="a run dir under bench/results/journals, or one home")
    ap.add_argument("--latest", action="store_true", help="use the newest run under bench/results/journals")
    ap.add_argument("--json", action="store_true", help="print the report as JSON")
    args = ap.parse_args()

    run = args.run
    if args.latest or run is None:
        runs = sorted((p for p in JOURNALS.glob("*") if p.is_dir()), key=lambda p: p.stat().st_mtime)
        if not runs:
            raise SystemExit(f"no runs under {JOURNALS}")
        run = runs[-1]
    if not run.is_dir():
        raise SystemExit(f"not a directory: {run}")

    report = summarize(run)
    if args.json:
        print(json.dumps(report, indent=2))
    else:
        show(report)


if __name__ == "__main__":
    main()
