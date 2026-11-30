"""Rankers for the capability retrieval benchmark (#439). Each takes a
request (and the previous assistant reply, for follow-ups) and returns a
`Pick`: units ranked best first, the units it would actually offer (zero,
one or several), and how long it took.

- `Bm25`: SQLite FTS5 over name words, description and context, with
  per-column weights, a boost when the request names an entry outright, and
  an offer threshold tuned on the dev split. An entry can be added, edited
  or archived between queries and counts on the next one.
- `Route`: construct's own router through the hidden `construct route`
  command, in `local` or `jev` mode. It only knows groups, MCP servers and
  skills, and it offers rather than ranks.
- `Bm25Jev`: the same BM25 shortlist, judged by Jev as one independent
  yes/no question per candidate (every candidate may be rejected).

The design choice a reader must know: a ranker's output is in units (what
construct switches on), never entries, so all three are scored on the same
thing (see catalog.py).
"""

import json
import os
import re
import sqlite3
import subprocess
import tempfile
import time
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path

import catalog

ROOT = Path(__file__).resolve().parents[2]
BIN = ROOT / "target" / "release" / "construct"
JEV_KEY = Path.home() / ".config" / "construct-bench-jev.key"
JEV_URL = "https://api.typesafe.ai/v1/systemone"

STOP = set("""a an the and or for with this that you your are can how what when use from into not all any but have has was will
about then them their its our out get set make please want need like just to of in on at by is it be do does did we i me my
so if as up no yes now there here some should would could also than which who why where".split()""".split())
NO_UNLESS = "Answer no if it can be done with only the local files and a shell, or if the evidence is insufficient."


@dataclass
class Pick:
    ranked: list  # [(unit, score)], best first
    offered: list  # units
    ms: float
    note: str = ""
    extra: dict = field(default_factory=dict)


def tokens(text: str) -> list:
    return [w for w in re.findall(r"[a-z0-9]+", catalog.words_of_name(text)) if w not in STOP and len(w) > 1]


class Bm25:
    """Field-weighted BM25 with an explicit-name boost."""

    def __init__(self, entries: list, weights=(3.0, 1.0, 0.5), boost: float = 4.0, min_score: float = 6.0, max_offer: int = 3, k: int = 8):
        self.weights, self.boost, self.min_score, self.max_offer, self.k = weights, boost, min_score, max_offer, k
        t0 = time.perf_counter()
        self.db = sqlite3.connect(":memory:")
        self.db.execute("create virtual table e using fts5(id unindexed, unit unindexed, names, description, context, tokenize='porter unicode61')")
        self.names = {}
        for x in entries:
            self.add(x)
        self.build_ms = (time.perf_counter() - t0) * 1000

    def close(self):
        self.db.close()

    __del__ = close

    def add(self, x: catalog.Entry):
        self.db.execute("insert into e values (?,?,?,?,?)", (x.id, x.unit, catalog.words_of_name(x.name), x.description, x.context))
        self.names[x.id] = (x.unit, catalog.words_of_name(x.name), catalog.words_of_name(x.unit.split(":", 1)[1]))

    def archive(self, entry_id: str):
        self.db.execute("delete from e where id = ?", (entry_id,))
        self.names.pop(entry_id, None)

    def edit(self, x: catalog.Entry):
        self.archive(x.id)
        self.add(x)

    def scores(self, text: str) -> dict:
        """unit -> best entry score for `text` (higher is better)."""
        toks = tokens(text)
        if not toks:
            return {}
        q = " OR ".join(f'"{w}"' for w in dict.fromkeys(toks))
        w = ", ".join(str(x) for x in (0.0, 0.0) + tuple(self.weights))
        rows = self.db.execute(f"select id, unit, -bm25(e, {w}) from e where e match ? order by bm25(e, {w}) limit 200", (q,)).fetchall()
        low = " " + " ".join(re.findall(r"[a-z0-9]+", catalog.words_of_name(text))) + " "
        out = {}
        for eid, unit, s in rows:
            _, name, unit_name = self.names.get(eid, (unit, "", ""))
            # Named outright: the entry's whole multi-word name, or its
            # server/skill name, appears in the request.
            if (len(name) > 3 and f" {name} " in low) or (len(unit_name) > 2 and f" {unit_name} " in low):
                s += self.boost
            out[unit] = max(out.get(unit, float("-inf")), s)
        return out

    def __call__(self, text: str, previous: str = "") -> Pick:
        t0 = time.perf_counter()
        s = self.scores(text if not previous else f"{text} {previous}")
        ranked = sorted(s.items(), key=lambda kv: (-kv[1], kv[0]))
        offered = [u for u, v in ranked[: self.max_offer] if v >= self.min_score]
        return Pick(ranked, offered, (time.perf_counter() - t0) * 1000)


class Route:
    """construct's router via `construct route`, one batch per call."""

    def __init__(self, entries: list, mode: str, bin: Path = BIN):
        self.mode, self.bin = mode, bin
        t0 = time.perf_counter()
        self.home = Path(tempfile.mkdtemp(prefix=f"capability-{mode}-"))
        units = catalog.units(entries)
        cfg = []
        for u, es in units.items():
            kind, _, name = u.partition(":")
            if kind == "skill":
                d = self.home / "skills" / name
                d.mkdir(parents=True)
                desc = es[0].description.replace("\n", " ")
                d.joinpath("SKILL.md").write_text(f"---\nname: {name}\ndescription: {desc}\n---\n\n# {name}\n\n1. ...\n")
            elif kind == "mcp":
                summary = es[0].context.split(": ", 1)[-1]
                cfg.append(f"[mcp.{json.dumps(name)}]\ncommand = \"false\"\ndescription = {json.dumps(summary)}\n")
        (self.home / "config.toml").write_text("\n".join(cfg))
        self.build_ms = (time.perf_counter() - t0) * 1000

    def batch(self, cases: list) -> list:
        env = {k: v for k, v in os.environ.items() if not k.startswith(("TYPESAFE", "CONSTRUCT", "OPENAI"))}
        env.update(CONSTRUCT_HOME=str(self.home), CONSTRUCT_ROUTER=self.mode)
        if self.mode == "jev":
            env["TYPESAFE_API_KEY"] = JEV_KEY.read_text().strip()
        inp = "".join(json.dumps({"request": c["text"], "previous": c.get("previous", "")}) + "\n" for c in cases)
        out = subprocess.run([str(self.bin), "route"], input=inp, capture_output=True, text=True, env=env, timeout=3600)
        if out.returncode:
            raise RuntimeError(f"construct route failed: {out.stderr[-500:]}")
        picks = []
        for line in out.stdout.splitlines():
            if not line.strip():
                continue
            r = json.loads(line)
            offered = [catalog.ROUTE_GROUPS.get(g, g) for g in r["groups"] if g != "skills"]
            offered += [f"skill:{n}" for n, _ in r["skills"]]
            picks.append(Pick([(u, 1.0) for u in offered], offered, r.get("ms", 0), r.get("note", ""), {"source": r.get("source")}))
        return picks


def jev_ask(state: dict, questions: dict, timeout: float = 10.0) -> dict:
    body = json.dumps({"model": "jev-latest", "state": state, "questions": questions}).encode()
    req = urllib.request.Request(JEV_URL, body, {"content-type": "application/json", "authorization": "Bearer " + JEV_KEY.read_text().strip()})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return json.loads(r.read())


KIND_PHRASE = {"group": "the assistant's", "tool": "the tools of", "skill": "the saved procedure", "script": "the script"}


class Bm25Jev:
    """BM25's top k, each candidate a Jev yes/no question; offers every
    candidate at or over `threshold`, best first, at most `max_offer`."""

    def __init__(self, bm25: Bm25, entries: list, k: int = 5, threshold: float = 0.5, max_offer: int = 3):
        self.bm25, self.k, self.threshold, self.max_offer = bm25, k, threshold, max_offer
        self.desc = {}
        for u, es in catalog.units(entries).items():
            e = es[0]
            text = e.context if e.kind == "tool" else f"{e.name}: {e.description}"
            self.desc[u] = (e.kind, text[:300])
        self.calls = 0

    def question(self, unit: str) -> str:
        kind, text = self.desc.get(unit, ("skill", unit))
        return f"Does `request` explicitly require {KIND_PHRASE[kind]} {text}? {NO_UNLESS}"

    def __call__(self, text: str, previous: str = "") -> Pick:
        t0 = time.perf_counter()
        base = self.bm25(text, previous)
        short = [u for u, _ in base.ranked[: self.k]]
        if not short:
            return Pick([], [], (time.perf_counter() - t0) * 1000, extra={"shortlist": []})
        qs = {f"c{i}": {"type": "noul", "instructions": self.question(u)} for i, u in enumerate(short)}
        state = {"request": text[:4000]}
        if previous:
            state["previous_reply"] = previous[:600]
        try:
            v = jev_ask(state, qs)
            self.calls += 1
        except Exception as e:  # noqa: BLE001 - a failed call is a recorded miss, not a crash
            return Pick([], [], (time.perf_counter() - t0) * 1000, note=f"jev failed: {e}", extra={"shortlist": short})
        probs = {u: float(((v.get("answers") or {}).get(f"c{i}") or {}).get("noul") or 0.0) for i, u in enumerate(short)}
        ranked = sorted(probs.items(), key=lambda kv: -kv[1])
        offered = [u for u, p in ranked if p >= self.threshold][: self.max_offer]
        return Pick(ranked, offered, (time.perf_counter() - t0) * 1000, extra={"shortlist": short, "model": v.get("model")})
