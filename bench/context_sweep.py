"""Which context window lets each harness do the work? (a window sweep)

One server, launched once at its largest window. `bench.py task --window W`
tells each harness the window is W and makes the recording proxy refuse any
prompt past it, so a smaller window is emulated without relaunching the
engine. Output is held constant (`BENCH_MAX_TOKENS`) so a small window isn't
also a smaller answer budget. Valid only if decode speed depends on how full
the context is, not on the window the server allocated: check that first
(qwen-engine docs/research/qwen4-window-overhead-*).

    # 0. what the tasks need: one uncapped run, then
    python3 bench/context_sweep.py demand bench/results/task-....json
    # 1. the sweep: the control (largest window) first, then the rest
    python3 bench/context_sweep.py run --out sweep.json --control 245760 \\
        --windows 49152 81920 131072 180224 -- \\
        --model M --upstream http://127.0.0.1:PORT/v1 --harness pi omp opencode \\
        --arm base:'' --tasks rust-replay-... --rounds 2 --no-warmup
    # 2. the answer
    python3 bench/context_sweep.py report sweep.json

`run` writes the manifest after every window and `--resume` skips the windows
it already has. `report` also takes ad hoc `--result W=PATH` pairs.
"""

import argparse
import json
import math
import os
import re
import statistics
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import wire_compaction  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
FRACTIONS = (0.3, 0.5, 0.75, 1.0)
STEP = 8192


def load(path) -> dict:
    return json.loads(Path(path).read_text())


def wire(run: dict, window) -> dict:
    """A run's wire scorecard, computed afresh for results from before bench.py stored it."""
    return run.get("wire") or wire_compaction.metrics(run.get("records") or [], window)


def pct(xs: list, q: float):
    if not xs:
        return None
    xs = sorted(xs)
    return xs[min(len(xs) - 1, math.ceil(q * len(xs)) - 1)]


def round_up(n: float) -> int:
    return int(math.ceil(n / STEP) * STEP)


# ---------------------------------------------------------------- demand


def demand(path, window=None) -> dict:
    """Per harness: each task's peak prompt and the windows to sweep."""
    data = load(path)
    window = window or data.get("window")
    out = {}
    for side, runs in (data.get("raw") or {}).items():
        peaks = {}
        censored = 0
        for r in runs:
            m = wire(r, window)
            peaks[r["task"]] = max(peaks.get(r["task"], 0), m["peak_prompt"])
            censored += m["overflows"] > 0
        p90 = pct(list(peaks.values()), 0.9) or 0
        out[side] = {
            "peaks": peaks,
            "p90": p90,
            "censored_runs": censored,
            "windows": sorted({round_up(f * p90) for f in FRACTIONS if p90}),
        }
    return out


def cmd_demand(a):
    d = demand(a.result, a.window)
    for side, x in d.items():
        print(f"{side}: p90 peak prompt {x['p90']:,} tokens -> sweep {', '.join(f'{w:,}' for w in x['windows'])}")
        for t, p in sorted(x["peaks"].items(), key=lambda kv: -kv[1]):
            print(f"  {t:32} {p:>9,}")
        if x["censored_runs"]:
            print(f"  ! {x['censored_runs']} run(s) hit the window: their peaks are a floor, not the demand; rerun larger")
    if a.json:
        Path(a.json).write_text(json.dumps(d, indent=1))


# ---------------------------------------------------------------- run


def cmd_run(a):
    out = Path(a.out)
    man = load(out) if a.resume and out.exists() else {"control": a.control, "max_tokens": a.max_tokens, "bench_args": a.bench_args, "windows": {}}
    order = ([a.control] if a.control else []) + [w for w in a.windows if w != a.control]
    # Unbuffered, or bench.py's per-run lines sit in its pipe buffer for hours.
    env = {**os.environ, "BENCH_MAX_TOKENS": str(a.max_tokens), "PYTHONUNBUFFERED": "1"}
    for w in order:
        if str(w) in man["windows"]:
            print(f"window {w}: have {man['windows'][str(w)]}, skipping")
            continue
        cmd = [sys.executable, str(ROOT / "bench/bench.py"), "task", "--window", str(w), *a.bench_args]
        print(f"window {w}: {' '.join(cmd)}", flush=True)
        saved = None
        with subprocess.Popen(cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, bufsize=1) as p:
            for line in p.stdout:
                sys.stdout.write(line)
                sys.stdout.flush()
                if m := re.match(r"saved (\S+)", line.strip()):
                    saved = m.group(1)
        if p.returncode or not saved:
            sys.exit(f"window {w}: bench.py exited {p.returncode} without a result; the manifest keeps the windows done so far (--resume)")
        man["windows"][str(w)] = saved
        out.write_text(json.dumps(man, indent=1))
    print(f"wrote {out}; next: python3 bench/context_sweep.py report {out}")


# ---------------------------------------------------------------- report


def cell(runs: list, window: int) -> dict:
    ms = [wire(r, window) for r in runs]
    med = lambda xs: statistics.median(xs) if xs else None  # noqa: E731
    rr = [m["rereads_after_cut"] for m in ms if m["rereads_after_cut"] is not None]
    return {
        "runs": len(runs),
        "passes": sum(bool(r.get("success")) for r in runs),
        "checks_median": med([sum(bool(v) for v in (r.get("checks") or {}).values()) for r in runs]),
        "wall_s_median": med([r.get("wall_s") or 0 for r in runs]),
        # What a passing solution costs, failures' time included; None with no pass.
        "wall_s_per_pass": (sum(r.get("wall_s") or 0 for r in runs) / passes) if (passes := sum(bool(r.get("success")) for r in runs)) else None,
        "cuts_median": med([m["cuts"] for m in ms]),
        "overflows": sum(m["overflows"] for m in ms),
        "ended_on_overflow": sum(m["ended_on_overflow"] for m in ms),
        "peak_fill_median": med([m["peak_fill"] for m in ms if m["peak_fill"] is not None]),
        "rereads_after_cut_median": med(rr) if rr else None,
        "side_tokens_median": med([m["side_tokens"] for m in ms]),
        "unintended": sum(r.get("unintended_changes") or 0 for r in runs),
        "by_task": {r["task"]: bool(r.get("success")) for r in runs},
    }


def report(windows: dict, control=None, tolerance: int = 1) -> dict:
    """windows: {window: result path or paths} (harnesses run in separate
    bench invocations merge by name). Per harness, a row per window and the
    knee: the smallest window within `tolerance` passes of the control (the
    largest window when none is named) whose runs didn't end on an overflow."""
    table = {}
    for w, paths in windows.items():
        merged = {}
        for path in [paths] if isinstance(paths, str) else paths:
            for side, runs in (load(path).get("raw") or {}).items():
                merged.setdefault(side, []).extend(runs)
        for side, runs in merged.items():
            table.setdefault(side, {})[int(w)] = cell(runs, int(w))
    out = {}
    for side, rows in table.items():
        ctl = control if control in rows else max(rows)
        need = rows[ctl]["passes"] - tolerance
        knee = next((w for w in sorted(rows) if rows[w]["ended_on_overflow"] == 0 and rows[w]["passes"] >= need and rows[w]["passes"] > 0), None)
        out[side] = {"control": ctl, "knee": knee, "rows": dict(sorted(rows.items()))}
    return out


def fmt(x, spec="", dash="-"):
    return dash if x is None else format(x, spec)


def cmd_report(a):
    if a.manifest:
        man = load(a.manifest)
        windows, control = man["windows"], man.get("control")
    else:
        windows, control = {}, a.control
    for kv in a.result:
        w, _, p = kv.partition("=")
        windows[w] = [*([windows[w]] if isinstance(windows.get(w), str) else windows.get(w, [])), p]
    if not windows:
        sys.exit("nothing to report: give a manifest or --result W=PATH")
    rep = report(windows, control, a.tolerance)
    for side, x in rep.items():
        print(f"\n{side}  (control {x['control']:,}; knee {fmt(x['knee'], ',', 'none: no window passes within tolerance of the control')})")
        print(f"  {'window':>8} {'pass':>7} {'checks':>6} {'wall/run':>9} {'wall/pass':>10} {'cuts':>5} {'ovf':>4} {'ended':>5} {'fill':>5} {'reread':>6} {'side':>6}")
        for w, c in x["rows"].items():
            print(
                f"  {w:>8,} {c['passes']:>3}/{c['runs']:<3} {fmt(c['checks_median'], '.1f'):>6} {fmt(c['wall_s_median'], '.0f'):>8}s {fmt(c['wall_s_per_pass'], '.0f'):>9}s "
                f"{fmt(c['cuts_median'], '.1f'):>5} {c['overflows']:>4} {c['ended_on_overflow']:>5} {fmt(c['peak_fill_median'], '.2f'):>5} "
                f"{fmt(c['rereads_after_cut_median'], '.1f'):>6} {fmt(c['side_tokens_median'] and c['side_tokens_median'] // 1000, '.0f'):>5}k"
            )
        tasks = sorted({t for c in x["rows"].values() for t in c["by_task"]})
        print("  per task (P pass, . fail, blank not run):  " + "  ".join(f"{w // 1024}k" for w in x["rows"]))
        for t in tasks:
            print(f"    {t:34} " + "  ".join(f"{'P' if c['by_task'].get(t) else ('.' if t in c['by_task'] else ' '):>{len(str(w // 1024)) + 1}}" for w, c in x["rows"].items()))
    if a.json:
        Path(a.json).write_text(json.dumps(rep, indent=1))


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    d = sub.add_parser("demand", help="peak prompt per task from an uncapped run, and the windows to sweep")
    d.add_argument("result")
    d.add_argument("--window", type=int, default=None, help="the window that run had, if the result doesn't say")
    d.add_argument("--json")
    r = sub.add_parser("run", help="bench.py task once per window")
    r.add_argument("--windows", type=int, nargs="+", required=True)
    r.add_argument("--control", type=int, default=None, help="the largest window, run first and judged against")
    r.add_argument("--max-tokens", type=int, default=16_384, help="output cap for every harness (BENCH_MAX_TOKENS)")
    r.add_argument("--out", required=True, help="manifest: window -> result file")
    r.add_argument("--resume", action="store_true")
    r.add_argument("bench_args", nargs=argparse.REMAINDER, help="after --: bench.py task arguments (not --window)")
    p = sub.add_parser("report", help="pass rate, cost and compaction per harness and window, and the knee")
    p.add_argument("manifest", nargs="?")
    p.add_argument("--result", action="append", default=[], metavar="W=PATH")
    p.add_argument("--control", type=int, default=None)
    p.add_argument("--tolerance", type=int, default=1, help="passes the knee may trail the control by")
    p.add_argument("--json")
    a = ap.parse_args(argv)
    if a.cmd == "run":
        a.bench_args = [x for x in a.bench_args if x != "--"]
        if "--window" in a.bench_args:
            sys.exit("--window is the sweep's to set")
    {"demand": cmd_demand, "run": cmd_run, "report": cmd_report}[a.cmd](a)


if __name__ == "__main__":
    main()
