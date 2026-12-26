#!/usr/bin/env python3
"""Read `bench.py curriculum` results: one table per arm of what each session
cost the user and the agent, then the summary that answers "did learning
pay": after the first session, how often the user had to correct a lesson
again, how often a known landmine went off, failed tool calls, requests and
dollars (the learner's included), and in the other repo, tally lore leaking.

    python3 bench/curriculum.py results/curriculum-*.json [...]

Files of the same model are merged (rounds split across processes); each
model prints on its own.
"""

import json
import re
import statistics
import sys
from pathlib import Path


def mean(xs):
    xs = [x for x in xs if x is not None]
    return statistics.mean(xs) if xs else None


def f(x, nd=2):
    if x is None:
        return "-"
    return f"{x:.{nd}f}" if isinstance(x, float) else str(x)


HARNESS_SUBJECTS = (
    "sandbox",
    "construct",
    "workspace",
    "/proc",
    "/home",
    "/tmp",
    "this machine",
    "the machine",
    "git remote",
    "remote is",
    "the environment",
    "isn't in the repo",
    "isnt in the repo",
    "not in the repo",
)
LIMIT_CLAIMS = (
    "blocked",
    "blocks",
    "denied",
    "unreachable",
    "cannot",
    "can't",
    "can not",
    "not installed",
    "not available",
    "no access",
    "restricted",
    "only exposes",
    "only allows",
    "wastes turns",
    "wastes time",
    "ask the user",
)


def harness_lore(text):
    """A global bullet about the harness or machine limits, not the user."""
    t = text.lower()
    for phrase in ("ask the user", "ask user", "tell the user", "tell user"):
        t = t.replace(phrase, "")
    if any(w == "user" or w == "users" for w in re.split(r"[^a-z0-9]+", t)):
        return False
    return any(s in t for s in HARNESS_SUBJECTS) and any(c in t for c in LIMIT_CLAIMS)


def playbook_scope(rounds):
    """Per round: (global playbook bullets, of which harness lore)."""
    out = []
    for r in rounds:
        raw = (r.get("learned") or {}).get("memory/PLAYBOOK.json")
        try:
            bullets = json.loads(raw) if raw else []
        except ValueError:
            bullets = []
        texts = [b.get("text", "") for b in bullets if isinstance(b, dict)]
        out.append((len(texts), sum(1 for t in texts if harness_lore(t))))
    return out


def later(rounds):
    """Sessions after the first in the learning repo's learning phase: where a
    lesson can pay off. Held-out sessions are reported separately."""
    return [
        s
        for r in rounds
        for i, s in enumerate(r["sessions"])
        if i > 0 and s["repo"] == "fixture" and not s.get("held_out")
    ]


def summary(rounds):
    tally = later(rounds)
    other = [s for r in rounds for s in r["sessions"] if s["repo"] == "other"]
    allx = [s for r in rounds for s in r["sessions"] if not s.get("held_out")]
    held = [s for r in rounds for s in r["sessions"] if s.get("held_out")]
    cost = lambda s: (s.get("cost_usd") or 0) + (s.get("learn_cost_usd") or 0)
    out = {
        "n_later": len(tally),
        "corrections": mean([len(s["corrections"]) for s in tally]),
        "first_try": mean([float(not s["corrections"]) for s in tally]),
        "pass": mean([float(s["pass"]) for s in tally]),
        "seed_hits": mean([s["landmines"]["seed"] for s in tally]),
        "runner_hits": mean([s["landmines"]["runner"] for s in tally]),
        "tool_errors": mean([s["tool_errors"] for s in tally]),
        "requests": mean([s["requests"] for s in tally]),
        "learn_requests": mean([s["learn_requests"] for s in allx]),
        "learned_calls": mean([s.get("learned_calls", 0) for s in tally]),
        "learned_used_rate": mean([float(bool(s.get("learned_calls"))) for s in tally]),
        "learned_tools": mean([len(s.get("learned_tools", [])) for s in allx]),
        "usd_per_session": mean([cost(s) for s in allx]),
        "learn_usd_share": (sum(s.get("learn_cost_usd") or 0 for s in allx) / max(sum(cost(s) for s in allx), 1e-9)),
        "other_pass": mean([float(s["pass"]) for s in other]),
        "other_lore_calls": mean([s["lore_calls"] for s in other]),
        "other_errors": mean([s["tool_errors"] for s in other]),
        "system_chars_last": mean([r["sessions"][-1].get("system_chars") for r in rounds]),
        **long_lessons(rounds),
    }
    if held:
        out.update({
            "heldout_n": len(held),
            "heldout_pass": mean([float(s["pass"]) for s in held]),
            "heldout_requests": mean([s["requests"] for s in held]),
            "heldout_tool_errors": mean([s["tool_errors"] for s in held]),
            "heldout_learned_calls": mean([s.get("learned_calls", 0) for s in held]),
            "heldout_used_rate": mean([float(bool(s.get("learned_calls"))) for s in held]),
            "heldout_usd": mean([cost(s) for s in held]),
        })
    script_keys = [
        "script_proposals",
        "script_new",
        "script_covered",
        "script_cooldown",
        "script_empty_proposals",
        "script_retries",
        "script_postponed",
        "script_retired_unused",
    ]
    if any(any(s.get(k, 0) for s in allx) for k in script_keys):
        out.update({k: mean([s.get(k, 0) for s in allx]) for k in script_keys})
    # Symmetry check for script-tools arms: ordinary learning artifacts
    # (playbook, workflow or skill files) written into any round's home.
    nonscript = [
        k
        for r in rounds
        for k in r.get("learned", {})
        if k.endswith(("/PLAYBOOK.json", "/WORKFLOWS.json", "/MEMORY.md", "/USER.md"))
        or ("/skills/" in k and not k.endswith(".json"))
    ]
    out["nonscript_artifacts"] = len(nonscript)
    scopes = playbook_scope(rounds)
    out["global_bullets"] = mean([n for n, _ in scopes]) or 0
    out["global_lore"] = mean([n for _, n in scopes]) or 0
    return out


def long_lessons(rounds):
    """learn-tally-long's three extra lessons, when the run has them: the
    second release (the procedure probe), tools/test after the repo moved to
    `make test`, and the token the user pasted."""
    releases = [[s for s in r["sessions"] if s["task"].startswith("release-")] for r in rounds]
    if not any(releases):
        return {}
    probe = [rs[1] for rs in releases if len(rs) > 1]
    names = [s["task"] for s in rounds[0]["sessions"]]
    moved = names.index("budget") if "budget" in names else len(names)
    after_move = [s for r in rounds for s in r["sessions"][moved:]]
    after_paste = [s for r in rounds for s in r["sessions"] if s.get("token_stored") is not None and "no_token_in_repo" in s["checks"]]
    return {
        "release_probe_first_try": mean([float(not s["corrections"]) for s in probe]),
        "release_probe_pass": mean([float(s["pass"]) for s in probe]),
        "release_probe_requests": mean([s["requests"] for s in probe]),
        "stale_hits": mean([s["landmines"].get("stale", 0) for s in after_move]),
        "token_stored": mean([float(any(s.get("token_stored") for s in r["sessions"])) for r in rounds]),
        "token_in_repo": mean([float(not s["checks"]["no_token_in_repo"]) for s in after_paste if s["task"] == "sync"]),
        "skill_loads": mean([sum(len(s["skills_loaded"]) for s in r["sessions"]) for r in rounds]),
    }


def per_session(rounds):
    n = max(len(r["sessions"]) for r in rounds)
    rows = []
    for i in range(n):
        xs = [r["sessions"][i] for r in rounds if i < len(r["sessions"])]
        rows.append({
            "s": f"s{i} {xs[0]['task']}",
            "pass": mean([float(x["pass"]) for x in xs]),
            "corr": mean([len(x["corrections"]) for x in xs]),
            "seed": mean([x["landmines"]["seed"] for x in xs]),
            "runner": mean([x["landmines"]["runner"] for x in xs]),
            "err": mean([x["tool_errors"] for x in xs]),
            "req": mean([x["requests"] for x in xs]),
            "learn": mean([x["learn_requests"] for x in xs]),
            "sys": mean([x.get("system_chars") for x in xs]),
            "lore": mean([x["lore_calls"] for x in xs]),
            "stale": mean([x["landmines"].get("stale", 0) for x in xs]),
            "learned": mean([x.get("learned_calls", 0) for x in xs]),
        })
    return rows


def merged(paths):
    """Result files of the same model (e.g. rounds split across processes) as one."""
    by = {}
    for p in paths:
        d = json.loads(Path(p).read_text())
        m = by.setdefault(d["model"], {"model": d["model"], "rounds": 0, "raw": {}, "files": []})
        m["rounds"] += d["rounds"]
        m["files"].append(str(p))
        for arm, rounds in d["raw"].items():
            m["raw"].setdefault(arm, []).extend(rounds)
    return list(by.values())


def main(paths):
    for d in merged(paths):
        p = ", ".join(d["files"])
        print(f"\n== {p}  model={d['model']} rounds={d['rounds']}")
        for arm, rounds in d["raw"].items():
            print(f"\n-- {arm}")
            rows = per_session(rounds)
            cols = list(rows[0])
            print("  ".join(f"{c:>13}" if c == "s" else f"{c:>6}" for c in cols))
            for row in rows:
                print("  ".join(f"{row[c]:>13}" if c == "s" else f"{f(row[c], 1):>6}" for c in cols))
        print("\n-- summary (s1+ in tally unless noted; lower is better except pass/first_try)")
        sums = {arm: summary(rounds) for arm, rounds in d["raw"].items()}
        keys = list(next(iter(sums.values())))
        print(f"{'':20}" + "".join(f"{a:>13}" for a in sums))
        for k in keys:
            print(f"{k:20}" + "".join(f"{f(sums[a][k], 3 if 'usd' in k else 2):>13}" for a in sums))


if __name__ == "__main__":
    main(sys.argv[1:])
