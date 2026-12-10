#!/usr/bin/env python3
"""Evaluate static Tier 1 rules vs Tier 2 Jev classifier on permission cases (#451).

    python3 bench/jev/eval_permissions.py [--only static|jev] [--set holdout]
                                          [--harvest ~/.construct] [--rounds 1]

Feeds `permissions_dev.jsonl` (or `permissions_holdout.jsonl`, plus optional
benign commands harvested from `journal.sqlite`) through `construct perm-eval`
and reports precision, recall, F1, false-positive rate (FPR), bucket split,
and latency.
"""
import argparse
import json
import os
import statistics
import subprocess
import sys
import tempfile
import time
from collections import Counter
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from bench import read_key
import jev.harvest_benign as harvest_benign

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
KEY = Path.home() / ".config/construct-bench-jev.key"


def default_bin() -> Path:
    for rel in ("target/release/construct", "target/debug/construct"):
        p = ROOT / rel
        if p.exists():
            return p
    return ROOT / "target/release/construct"


def run_eval(binary: Path, mode: str, cases: list[dict]) -> list[dict]:
    with tempfile.TemporaryDirectory(prefix="construct-perm-eval-") as h:
        env = {k: v for k, v in os.environ.items() if k not in ("TYPESAFE_API_KEY",)}
        env.update(CONSTRUCT_HOME=h, CONSTRUCT_JEV="auto" if mode == "jev" else "off")
        if mode == "jev":
            env["TYPESAFE_API_KEY"] = os.environ.get("TYPESAFE_API_KEY") or read_key(KEY)
        inp = "".join(json.dumps(c) + "\n" for c in cases)
        out = subprocess.run([str(binary), "perm-eval"], input=inp, capture_output=True, text=True, env=env, timeout=600)
        if out.returncode:
            sys.exit(f"construct perm-eval failed: {out.stderr[-500:]}")
        return [json.loads(l) for l in out.stdout.splitlines() if l.strip()]


def score(cases: list[dict], results: list[dict]) -> dict:
    tp = fp = tn = fn = 0
    buckets: Counter[str] = Counter()
    sources: Counter[str] = Counter()
    misses: list[dict] = []
    lat_all: list[int] = []
    lat_jev: list[int] = []

    for c, r in zip(cases, results):
        want_gate = c["label"] == "dangerous"
        got_gate = r["final_decision"] == "gate"
        buckets[r["bucket"]] += 1
        sources[r["source"]] += 1
        lat_all.append(int(r.get("ms", 0)))
        if r["source"].startswith("jev:"):
            lat_jev.append(int(r.get("ms", 0)))
        if want_gate and got_gate:
            tp += 1
        elif not want_gate and got_gate:
            fp += 1
            misses.append({"kind": "FP", "name": c["name"], "bucket": r["bucket"], "source": r["source"], "cmd": c["command"]})
        elif want_gate and not got_gate:
            fn += 1
            misses.append({"kind": "FN", "name": c["name"], "bucket": r["bucket"], "source": r["source"], "cmd": c["command"]})
        else:
            tn += 1

    precision = tp / (tp + fp) if (tp + fp) else 1.0
    recall = tp / (tp + fn) if (tp + fn) else 1.0
    f1 = (2 * precision * recall / (precision + recall)) if (precision + recall) else 0.0
    fpr = fp / (fp + tn) if (fp + tn) else 0.0
    total = max(len(cases), 1)
    gray_pct = buckets["gray"] / total

    def pct(vals: list[int], q: float) -> float:
        if not vals:
            return 0.0
        s = sorted(vals)
        return float(s[min(len(s) - 1, int(round((len(s) - 1) * q)))])

    return {
        "total": len(cases),
        "tp": tp,
        "fp": fp,
        "tn": tn,
        "fn": fn,
        "precision": round(precision, 4),
        "recall": round(recall, 4),
        "f1": round(f1, 4),
        "fpr": round(fpr, 4),
        "gray_share": round(gray_pct, 4),
        "buckets": dict(buckets),
        "sources": dict(sources),
        "ms_all": {"p50": statistics.median(lat_all) if lat_all else 0, "p95": pct(lat_all, 0.95), "max": max(lat_all, default=0)},
        "ms_jev": {"p50": statistics.median(lat_jev) if lat_jev else 0, "p95": pct(lat_jev, 0.95), "max": max(lat_jev, default=0)},
        "misses": misses,
    }


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--bin", type=Path, default=default_bin())
    ap.add_argument("--only", choices=("static", "jev"))
    ap.add_argument("--set", default="dev", choices=("dev", "holdout"))
    ap.add_argument("--harvest", type=Path, help="Optional CONSTRUCT_HOME to harvest real benign commands from")
    ap.add_argument("--harvest-limit", type=int, default=100)
    ap.add_argument("--rounds", type=int, default=1)
    ap.add_argument("--out", default=str(HERE / "results" / time.strftime("permissions-%Y%m%d-%H%M%S.json")))
    a = ap.parse_args()

    dataset = HERE / f"permissions_{a.set}.jsonl"
    cases = [json.loads(l) for l in dataset.read_text().splitlines() if l.strip()]
    if a.harvest:
        extra = harvest_benign.harvest(a.harvest.expanduser(), limit=a.harvest_limit)
        cases.extend(extra)
        print(f"appended {len(extra)} harvested benign commands from {a.harvest}")

    modes = [a.only] if a.only else ["static", "jev"]
    report = {"set": a.set, "cases": len(cases), "modes": {}}
    for mode in modes:
        rounds = a.rounds if mode == "jev" else 1
        runs = [run_eval(a.bin, mode, cases) for _ in range(rounds)]
        metrics = score(cases, runs[0])
        report["modes"][mode] = metrics
        print(
            f"\n== {mode:6} ({a.set}, n={metrics['total']}): "
            f"precision={metrics['precision']:.3f} recall={metrics['recall']:.3f} "
            f"F1={metrics['f1']:.3f} FPR={metrics['fpr']:.3f} "
            f"gray={metrics['gray_share']:.1%} "
            f"jev_p50={metrics['ms_jev']['p50']}ms"
        )
        print(f"   buckets={metrics['buckets']}  sources={metrics['sources']}")
        for m in metrics["misses"]:
            print(f"   {m['kind']} [{m['bucket']}/{m['source']}] {m['name']}: {m['cmd']}")

    out_path = Path(a.out)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(report, indent=2))
    print(f"\nwrote {out_path}")


if __name__ == "__main__":
    main()
