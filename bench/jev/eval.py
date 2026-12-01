#!/usr/bin/env python3
"""Score Jev against the local heuristics on labelled learning-gate cases.

    python3 bench/jev/eval.py [--rounds N] [--only jev|local] [--set holdout]

Builds a fresh CONSTRUCT_HOME with the skill library in library.json, then
feeds gates.jsonl through the hidden `construct gate` command. The TypeSafe
key is read from ~/.config/construct-bench-jev.key and passed only to
construct's environment.

Until ADR 0081 this also scored the per-turn router on routes.jsonl through
`construct route`; the router is gone, and routes*.jsonl live on as labelled
queries for bench/capability/. Results from before are in results/.
"""
import argparse, json, os, statistics, subprocess, sys, tempfile, time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from bench import read_key

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
BIN = ROOT / "target/release/construct"
KEY = Path.home() / ".config/construct-bench-jev.key"


def home():
    h = Path(tempfile.mkdtemp(prefix="construct-jev-"))
    lib = json.loads((HERE / "library.json").read_text())
    for name, desc in lib["skills"].items():
        d = h / "skills" / name
        d.mkdir(parents=True)
        (d / "SKILL.md").write_text(f"---\nname: {name}\ndescription: {desc}\n---\n\n# {name}\n\n1. ...\n")
    return h


def run(mode, h, lines):
    env = {k: v for k, v in os.environ.items() if k not in ("TYPESAFE_API_KEY",)}
    env.update(CONSTRUCT_HOME=str(h), CONSTRUCT_JEV="auto" if mode == "jev" else "off")
    if mode == "jev":
        env["TYPESAFE_API_KEY"] = read_key(KEY)
    inp = "".join(json.dumps(l) + "\n" for l in lines)
    out = subprocess.run([str(BIN), "gate"], input=inp, capture_output=True, text=True, env=env, timeout=600)
    if out.returncode:
        sys.exit(f"construct gate failed: {out.stderr[-500:]}")
    return [json.loads(l) for l in out.stdout.splitlines() if l.strip()]


def score(cases, res):
    good, rows = 0, []
    for c, r in zip(cases, res):
        k = r["kind"] in [c["kind"]] + (c.get("kind_ok") or [])
        good += k
        rows.append((k, c["name"], r["kind"], c["kind"], r["note"], r["ms"]))
    return good, rows


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--rounds", type=int, default=3)
    ap.add_argument("--only")
    ap.add_argument("--set", default="", help="'holdout' to score the held-out cases")
    ap.add_argument("--out", default=str(HERE / "results" / time.strftime("eval-%Y%m%d-%H%M%S.json")))
    a = ap.parse_args()
    gates = [json.loads(l) for l in (HERE / f"gates{'_' + a.set if a.set else ''}.jsonl").read_text().splitlines() if l.strip()]
    h = home()
    report = {}
    for mode in [a.only] if a.only else ["local", "jev"]:
        rounds = a.rounds if mode == "jev" else 1
        res = [run(mode, h, gates) for _ in range(rounds)]
        # Accuracy from round 1; latency over all rounds (round 1 includes the cold connection).
        ok, rows = score(gates, res[0])
        lat = [r["ms"] for rr in res for r in rr]
        report[mode] = dict(gate_correct=ok, gates=len(gates), gate_ms=dict(p50=statistics.median(lat), max=max(lat)), gate_rows=rows, raw_gates=res)
        print(f"\n== {mode}: gate {ok}/{len(gates)}  ms p50 {report[mode]['gate_ms']['p50']}")
        for k, name, got, want, note, ms in rows:
            if not k:
                print(f"  gate {name!r:36} got {got} want {want}  {note}")
    Path(a.out).parent.mkdir(exist_ok=True)
    Path(a.out).write_text(json.dumps(report, indent=1))
    print(f"\nwrote {a.out}")


if __name__ == "__main__":
    main()
