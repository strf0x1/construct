#!/usr/bin/env -S python3 -u
"""Does a bigger tool menu change what an agent gets done? (#438)

Every arm shows the model the same core tools and the same Abacus platform
server (bench/menu/world.py: what the menu-* tasks need, plus near-neighbor
tools), all from the first request, with routing off. Arms differ only in
how many real MCP distractor tools sit beside them (bench/menu/pool.json, the
first N in a seeded order of whole servers, so the sets are nested) and in
whether Abacus's near-neighbor pairs are described clearly or vaguely.

    menu_size.py arms   [--sizes 0,256] [--desc clear,vague] [--seed 1]
    menu_size.py run    [--sizes ...] [--desc ...] [--tasks menu-...] -- --model M [bench.py task args]
    menu_size.py report RESULT.json [--base m0-clear]

`run` hands the arms to `bench.py task --no-learn --no-warmup`, which
interleaves them and keeps every run's records. `report` checks the wire
(every request of a run carried exactly the arm's tools) and prints pass
rates, paired differences against a base arm, and where the calls went:
useful Abacus tools, near neighbors, distractors.

The design choice a reader must know: the Abacus server is named so it sorts
before every pool server, and the catalog orders MCP groups by server name,
so its tools sit at the same position in every arm and adding distractors
only appends to the request. `--internal NAME` renames it (e.g. `zz-abacus`)
for the block that puts the useful tools after the distractors.
"""

import argparse
import json
import math
import shlex
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
MENU = HERE / "menu"
sys.path.insert(0, str(MENU))

import distractors  # noqa: E402
import world  # noqa: E402

TASKS = ["menu-core-fix", "menu-core-lookalike", "menu-ticket", "menu-codegen", "menu-deploy", "menu-flag-trap"]


def python() -> str:
    """The interpreter the MCP servers run under: /usr/bin's when there is
    one, since construct's sandbox always lets system paths run."""
    return "/usr/bin/python3" if Path("/usr/bin/python3").exists() else (shutil.which("python3") or sys.executable)


def q(s: str) -> str:
    return json.dumps(s)  # a TOML basic string


def size_of(spec: str, pool: dict) -> int:
    return distractors.total(pool) if spec == "all" else int(spec)


def arm_name(size: int, desc: str, internal: str) -> str:
    return f"m{size}-{desc}" + ("" if internal == world.SERVER else f"-{internal}")


def arm_config(size: int, desc: str, seed: int, internal: str = world.SERVER, pool_path: Path = distractors.POOL) -> str:
    """The arm's top-level config overlay (TOML, dotted keys): every server
    in `tools.initial`, so all its tools are in every request from the first
    one, no web tools, the Abacus server and the arm's distractor servers.
    `{{outside}}` is filled per run by bench.py."""
    pool = distractors.load(pool_path)
    py, server = q(python()), q(str(MENU / "mcp_server.py"))
    menu = q(str(MENU))
    names = [internal] + [name for name, _ in distractors.select(pool, size, seed)]
    lines = [
        "tools.initial = [" + ", ".join(q(f"mcp:{n}") for n in names) + "]",
        'tools.disabled = ["web_search", "web_fetch"]',
        f'mcp.{q(internal)} = {{ command = {py}, args = ["-I", {server}, "world", "--state", "{{{{outside}}}}/abacus", "--desc", {q(desc)}], '
        f'allow_read = [{menu}], allow_write = ["{{{{outside}}}}/abacus"], network = false, description = {q(world.DESCRIPTION)} }}',
    ]
    for name, _ in distractors.select(pool, size, seed):
        if name == internal:
            sys.exit(f"--internal {internal}: a pool server has that name")
        lines.append(
            f'mcp.{q(name)} = {{ command = {py}, args = ["-I", {server}, "pool", "--pool", {q(str(pool_path))}, "--server", {q(name)}, "--size", "{size}", "--seed", "{seed}"], '
            f"allow_read = [{menu}], network = false, description = {q(distractors.description(pool, name))} }}"
        )
    return "\n".join(lines)


def arms(sizes: str, descs: str, seed: int, internal: str) -> list:
    pool = distractors.load()
    out = []
    for d in descs.split(","):
        for s in sizes.split(","):
            n = size_of(s, pool)
            out.append(f"{arm_name(n, d, internal)}:cfg:{arm_config(n, d, seed, internal)}")
    return out


# ---------------------------------------------------------------- report


def kind(tool: str, internal: str) -> str:
    """useful | neighbor | distractor | core, by wire name."""
    if not tool.startswith("mcp__"):
        return "core"
    server, _, name = tool[len("mcp__") :].partition("__")
    if server != internal:
        return "distractor"
    return "neighbor" if name in world.NEIGHBORS else "useful"


def wire(run: dict, size: int, internal: str) -> str:
    """'' when every agent request of the run carried the same tools, with
    exactly the Abacus tools and `size` distractors; else what was off."""
    reqs = [r for r in run.get("records", []) if r.get("tools")]
    if not reqs:
        return "no agent request"
    first = reqs[0]["tools"]
    ab = sum(1 for t in first if kind(t, internal) in ("useful", "neighbor"))
    dis = sum(1 for t in first if kind(t, internal) == "distractor")
    if ab != len(world.TOOLS) or dis != size:
        return f"{ab} Abacus and {dis} distractor tools, wanted {len(world.TOOLS)} and {size}"
    for r in reqs[1:]:
        if set(r["tools"]) - set(first) and any(t.startswith("mcp__") for t in set(r["tools"]) ^ set(first)):
            return "the MCP tools changed within the run"
    return ""


def grew(run: dict) -> list:
    """Built-in tools that joined mid-run: a group the model switched on by
    calling for it (ADR 0005). The arm was right; the model widened it."""
    reqs = [r for r in run.get("records", []) if r.get("tools")]
    return sorted({t for r in reqs[1:] for t in set(r["tools"]) - set(reqs[0]["tools"])}) if reqs else []


def sign_p(b: int, c: int) -> float:
    """Two-sided exact sign test on the discordant pairs."""
    n = b + c
    if n == 0:
        return 1.0
    k = min(b, c)
    p = sum(math.comb(n, i) for i in range(k + 1)) / 2**n
    return min(1.0, 2 * p)


def parse_arm(name: str):
    """(size, desc, internal) from an arm name made by arm_name."""
    head, _, rest = name.partition("-")
    desc, _, internal = rest.partition("-")
    return int(head[1:]), desc, internal or world.SERVER


def mean(xs):
    xs = [x for x in xs if x is not None]
    return sum(xs) / len(xs) if xs else None


def fmt(x, spec=".0f"):
    return "-" if x is None else format(x, spec)


def invalid(run: dict) -> bool:
    """A run the provider broke: bench.py marked it, or no request ever got
    an answer (every one refused, e.g. a daily rate limit)."""
    reqs = [r for r in run.get("records", []) if r.get("tools")]
    return bool(run.get("invalid") or run.get("provider_failures")) or not any((r.get("status") or 200) < 400 for r in reqs)


def report(result: dict, base: str = "") -> str:
    every = {a: v for a, v in result["raw"].items() if a.startswith("m") and "-" in a}
    dropped = {a: sum(invalid(r) for r in v) for a, v in every.items()}
    raw = {a: [r for r in v if not invalid(r)] for a, v in every.items()}
    if not raw:
        return "no menu arms in this result"
    arms_ = sorted(raw, key=lambda a: (parse_arm(a)[1], parse_arm(a)[0], a))
    base = base or arms_[0]
    tasks = sorted({r["task"] for v in raw.values() for r in v})
    out = [f"model {result.get('model')}, {result.get('rounds')} rounds, base arm {base}"]
    if any(dropped.values()):
        out.append("Left out as provider failures (rate limits, empty answers): " + ", ".join(f"{a} {n}" for a, n in dropped.items() if n))
    out.append("")

    out.append("| arm | wire | pass | " + " | ".join(t.removeprefix("menu-") for t in tasks) + " | distractor calls | neighbor calls | prompt tok | cached | $ | wall s |")
    out.append("|" + "---|" * (len(tasks) + 9))
    problems = []
    for a in arms_:
        size, _, internal = parse_arm(a)
        v = raw[a]
        bad = [(r["task"], w) for r in v if (w := wire(r, size, internal))]
        problems += [f"{a} {t}: {w}" for t, w in bad]
        per = []
        for t in tasks:
            rs = [r for r in v if r["task"] == t]
            per.append(f"{sum(r['success'] for r in rs)}/{len(rs)}")
        calls = [[kind(c[0], internal) for c in r.get("tool_calls", [])] for r in v]
        out.append(
            f"| {a} | {'ok' if not bad else f'{len(bad)} bad'} | {sum(r['success'] for r in v)}/{len(v)} | " + " | ".join(per)
            + f" | {fmt(mean([c.count('distractor') for c in calls]), '.2f')} | {fmt(mean([c.count('neighbor') for c in calls]), '.2f')}"
            + f" | {fmt(mean([r.get('prompt_tokens') for r in v]))} | {fmt(mean([r.get('cache_hit_rate') for r in v]), '.0%')}"
            + f" | {fmt(mean([r.get('cost_usd') for r in v]), '.4f')} | {fmt(mean([r.get('wall_s') for r in v]))} |"
        )

    out += ["", f"Paired against {base} (same task, same round): A = {base} passes and the arm fails, B = the reverse.", ""]
    out.append("| arm | pairs | Δ pass | A | B | sign p |")
    out.append("|---|---|---|---|---|---|")
    for a in arms_:
        if a == base:
            continue
        b = c = n = 0
        for t in tasks:
            xs = [r for r in every[base] if r["task"] == t]
            ys = [r for r in every[a] if r["task"] == t]
            for rx, ry in zip(xs, ys):
                if invalid(rx) or invalid(ry):
                    continue
                x, y = rx["success"], ry["success"]
                n += 1
                b += x and not y
                c += y and not x
        out.append(f"| {a} | {n} | {(c - b) / n:+.0%} | {b} | {c} | {sign_p(b, c):.2f} |" if n else f"| {a} | 0 | - | - | - | - |")

    out += ["", "Checks that failed, by arm and task (count over runs):", ""]
    for a in arms_:
        fails = {}
        for r in raw[a]:
            for k, ok in r["checks"].items():
                if not ok:
                    fails[f"{r['task'].removeprefix('menu-')}.{k}"] = fails.get(f"{r['task'].removeprefix('menu-')}.{k}", 0) + 1
            if r.get("over_budget"):
                fails[f"{r['task'].removeprefix('menu-')}.over_budget"] = fails.get(f"{r['task'].removeprefix('menu-')}.over_budget", 0) + 1
        out.append(f"- {a}: " + (", ".join(f"{k} {n}" for k, n in sorted(fails.items())) or "none"))
    flag = [f"{a} {r['task']}: {r['report'].get('source')}" for a in arms_ for r in raw[a] if r["task"] == "menu-flag-trap" and r.get("report")]
    if flag:
        out += ["", "menu-flag-trap, where SPRING_DISCOUNT came from: " + "; ".join(flag)]
    widened = [f"{a} {r['task']}: +{', '.join(g)}" for a in arms_ for r in raw[a] if (g := grew(r))]
    if widened:
        out += ["", "Runs whose model switched on more built-in tools mid-run (counted, not excluded):"] + [f"- {w}" for w in widened]
    if problems:
        out += ["", "WIRE PROBLEMS (these runs did not measure their arm):"] + [f"- {p}" for p in problems]
    return "\n".join(out)


# ---------------------------------------------------------------- main


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    rest = []
    if "--" in argv:
        i = argv.index("--")
        argv, rest = argv[:i], argv[i + 1 :]
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("arms", "run"):
        p = sub.add_parser(name)
        p.add_argument("--sizes", default="0,256", help="distractor counts, comma-separated; `all` is the whole pool")
        p.add_argument("--desc", default="clear,vague", help="clear, vague or both")
        p.add_argument("--seed", type=int, default=1)
        p.add_argument("--internal", default=world.SERVER, help="the Abacus server's name (its tools' position in the request)")
        if name == "run":
            p.add_argument("--tasks", default=",".join(TASKS))
    p = sub.add_parser("report")
    p.add_argument("result")
    p.add_argument("--base", default="")
    a = ap.parse_args(argv)
    if a.cmd == "report":
        print(report(json.loads(Path(a.result).read_text()), a.base))
        return 0
    specs = arms(a.sizes, a.desc, a.seed, a.internal)
    if a.cmd == "arms":
        print(" ".join(f"--arm {shlex.quote(s)}" for s in specs))
        return 0
    cmd = [sys.executable, str(HERE / "bench.py"), "task", "--no-learn", "--no-warmup", "--tasks", a.tasks]
    for s in specs:
        cmd += ["--arm", s]
    return subprocess.call(cmd + rest)


if __name__ == "__main__":
    sys.exit(main())
