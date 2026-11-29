#!/usr/bin/env python3
"""Generate the capability benchmark's synthetic data (#439) with local
models, then freeze it under data/.

    python3 bench/capability/gen.py all [--base http://127.0.0.1:8000/v1]
    python3 bench/capability/gen.py skills|siblings|scripts|queries|judge

Phases, each writing one file (rerun one to redo it):
  skills    data/skills.jsonl   learned-style skills, 12 per family
  siblings  (appends)           a confusable sibling for some skills
  scripts   data/scripts.jsonl  4 tool scripts per family
  queries   data/queries_raw.jsonl  requests written from ONE target's name
            and description (explicit, paraphrase, implied), core-only
            requests and lookalikes, two-capability requests, follow-ups
  judge     data/queries.jsonl  a second model (another lineage) marks other
            candidates that would serve as well, and drops requests that do
            not need their target or core requests that need something

The design choice a reader must know: a request is written from its target
alone, never from the catalog, so its wording cannot lean on what the
rankers index; the judge sees a pooled shortlist (BM25 and construct's local
router, TREC-style) only to find acceptable alternatives. Generator and
judge are different model families, and both are recorded in
data/manifest.json with the seed and the counts.
"""

import argparse
import concurrent.futures as cf
import json
import random
import re
import sys
import threading
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

import catalog  # noqa: E402

DATA = catalog.DATA
GEN_MODEL = "strata-flash-next"  # Qwen lineage
JUDGE_MODEL = "inkling-2-mini"  # Thinking Machines lineage
SEED = 439
BASE = "http://127.0.0.1:8000/v1"


def chat(model: str, prompt: str, max_tokens: int = 6000, temperature: float = 0.8) -> str:
    body = json.dumps({"model": model, "messages": [{"role": "user", "content": prompt}], "max_tokens": max_tokens, "temperature": temperature}).encode()
    for attempt in range(8):
        try:
            req = urllib.request.Request(f"{BASE}/chat/completions", body, {"content-type": "application/json"})
            with urllib.request.urlopen(req, timeout=900) as r:
                d = json.loads(r.read())
            return d["choices"][0]["message"]["content"] or ""
        except Exception as e:  # noqa: BLE001 - retried, then raised
            if attempt == 7:
                raise
            print(f"  retry after {e}", file=sys.stderr, flush=True)
            time.sleep(15 * (attempt + 1))
    return ""


def ask_json(model: str, prompt: str, want=list, tries: int = 3, **kw):
    """chat() until the reply parses as `want` (a reply cut off at the token
    limit does not), or None."""
    for _ in range(tries):
        x = parse(chat(model, prompt, **kw))
        if isinstance(x, want) and x:
            return x
    return None


def parse(text: str):
    """The JSON value in a reply, tolerating fences and prose around it."""
    text = re.sub(r"```(?:json)?", "", text)
    # The outermost value starts at whichever bracket comes first: a dict
    # holding a list must not parse as that list.
    pairs = sorted((("[", "]"), ("{", "}")), key=lambda p: (text.find(p[0]) == -1, text.find(p[0])))
    for open_, close in pairs:
        i, j = text.find(open_), text.rfind(close)
        if i != -1 and j > i:
            try:
                return json.loads(text[i : j + 1])
            except ValueError:
                continue
    return None


WORKERS = 2  # a local llama.cpp server answers 503 past its slots


def pmap(fn, items):
    with cf.ThreadPoolExecutor(WORKERS) as ex:
        return list(ex.map(fn, items))


def write_jsonl(path: Path, rows: list):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("".join(json.dumps(r, ensure_ascii=False) + "\n" for r in rows))


def read_jsonl(path: Path) -> list:
    return [json.loads(line) for line in path.read_text().splitlines() if line.strip()] if path.exists() else []


def kebab(s: str) -> str:
    return re.sub(r"[^a-z0-9]+", "-", s.lower()).strip("-")[:48]


# ---------------------------------------------------------------- entries

SKILL_STYLE = """Examples of the style (a skill is a saved procedure a coding agent learned while working with a team):
- rust-release: Cut a release of a Rust crate: bump version, update CHANGELOG, tag, cargo publish, verify on crates.io
- git-bisect: Find the commit that introduced a regression with git bisect run and a deterministic test script
- postgres-migration: Write and apply a Postgres schema migration safely: lock timeouts, backfill in batches, verify row counts, rollback plan"""


def skills():
    def one(fam):
        prompt = (f"{SKILL_STYLE}\n\nWrite 12 different skills for a team working on {fam.replace('-', ' ')}. "
                  "Each is a concrete multi-step procedure, not a general ability. Make 3 of them specific to this team's own "
                  "made-up internal services or repositories (invent short names). Return a JSON list of "
                  '{"name": kebab-case, "description": one sentence in the style above}. JSON only.')
        rows = ask_json(GEN_MODEL, prompt) or []
        return [{"name": kebab(r["name"]), "description": r["description"].strip(), "family": fam, "tags": ["generated"]} for r in rows if isinstance(r, dict) and r.get("name") and r.get("description")]

    # Incremental: keep what is there, fill families that came back short.
    rows = [r for r in read_jsonl(DATA / "skills.jsonl") if "sibling" not in r.get("tags", [])]
    seen = set(json.loads(catalog.LIBRARY.read_text())["skills"]) | {r["name"] for r in rows}
    have = {f: sum(r["family"] == f for r in rows) for f in catalog.FAMILIES}
    for batch in pmap(one, [f for f in catalog.FAMILIES if have[f] < 8]):
        for r in batch:
            if r["name"] not in seen:
                seen.add(r["name"])
                rows.append(r)
    write_jsonl(DATA / "skills.jsonl", rows)
    print(f"skills: {len(rows)}")


def siblings():
    rows = read_jsonl(DATA / "skills.jsonl")
    lib = [{"name": n, "description": d, "family": "library"} for n, d in json.loads(catalog.LIBRARY.read_text())["skills"].items()]
    rng = random.Random(SEED)
    pool = [r for r in rows if "sibling" not in r.get("tags", [])]
    chosen = rng.sample(pool, min(40, len(pool))) + lib[:10]

    def one(r):
        prompt = (f"{SKILL_STYLE}\n\nHere is a skill:\n- {r['name']}: {r['description']}\n\n"
                  "Write ONE different skill that someone skimming a list could easily confuse with it: same area and similar "
                  "words, but for a different situation, tool or step, so using the wrong one would be a mistake. Return JSON "
                  '{"name": kebab-case, "description": one sentence}. JSON only.')
        x = ask_json(GEN_MODEL, prompt, want=dict)
        if not isinstance(x, dict) or not x.get("name"):
            return None
        return {"name": kebab(x["name"]), "description": x["description"].strip(), "family": r["family"] if r["family"] != "library" else "rust-tooling", "tags": ["generated", "sibling"], "sibling_of": f"skill:{r['name']}"}

    seen = {r["name"] for r in rows} | {r["name"] for r in lib}
    added = 0
    for x in pmap(one, chosen):
        if x and x["name"] not in seen:
            seen.add(x["name"])
            rows.append(x)
            added += 1
    write_jsonl(DATA / "skills.jsonl", rows)
    print(f"siblings: {added}")


def scripts():
    def one(fam):
        prompt = (f"A coding agent can call small project scripts as tools. Write 4 scripts a team working on {fam.replace('-', ' ')} "
                  "would keep in their repository for a repeatable task (each does one job and takes a few arguments). Return a JSON list of "
                  '{"name": snake_case, "description": one or two sentences saying what it does and when to use it}. JSON only.')
        rows = ask_json(GEN_MODEL, prompt) or []
        return [{"name": re.sub(r"[^a-z0-9_]", "_", r["name"].lower())[:48], "description": r["description"].strip(), "family": fam, "tags": ["generated"]} for r in rows if isinstance(r, dict) and r.get("name") and r.get("description")]

    rows, seen = [], set()
    for batch in pmap(one, catalog.FAMILIES):
        for r in batch:
            if r["name"] not in seen:
                seen.add(r["name"])
                rows.append(r)
    write_jsonl(DATA / "scripts.jsonl", rows)
    print(f"scripts: {len(rows)}")


# ---------------------------------------------------------------- queries

KIND_TEXT = {
    "skill": "a saved procedure (skill) the agent can load",
    "script": "a project script the agent can run as a tool",
    "tool": "a tool from an MCP server the agent can connect to",
    "group": "a built-in capability of the agent",
}


def rare_words(e) -> list:
    common = set("the and for with this that from into your a an of to in on by or is it its use when".split())
    ws = re.findall(r"[a-z0-9]+", f"{catalog.words_of_name(e.name)} {e.description}".lower())
    return sorted({w for w in ws if len(w) > 4 and w not in common})[:12]


def targets(entries: list, rng: random.Random) -> list:
    by_kind = {}
    for e in entries:
        by_kind.setdefault(e.kind, []).append(e)
    skills_ = [e for e in by_kind["skill"] if "generated" in e.tags]
    sib = [e for e in skills_ if "sibling" in e.tags]
    plain = [e for e in skills_ if "sibling" not in e.tags]
    tools = [e for e in by_kind["tool"] if e.description and len(e.description) > 25]
    # one tool per server at most, so a server is not over-represented
    per_server = {}
    for e in rng.sample(tools, len(tools)):
        per_server.setdefault(e.unit, e)
    out = rng.sample(plain, min(60, len(plain))) + rng.sample(sib, min(20, len(sib)))
    out += rng.sample(by_kind.get("script", []), min(32, len(by_kind.get("script", []))))
    out += rng.sample(list(per_server.values()), min(40, len(per_server)))
    return out


def query_set(e) -> list:
    ctx = f" It belongs to the {e.context}" if e.kind == "tool" else ""
    avoid = ", ".join(rare_words(e))
    prompt = (f"A developer is working with a coding agent in a terminal. The agent has {KIND_TEXT[e.kind]}:\n"
              f"  {e.name}: {e.description}{ctx}\n\n"
              "Write three requests the developer might type, each one sentence or two, natural and specific (invent file names, "
              "service names or numbers where it helps):\n"
              "1. explicit: asks for this by name or names the system it works with.\n"
              f"2. paraphrase: needs exactly this, but avoids these words: {avoid}.\n"
              "3. implied: a concrete task where this would be needed, without asking for it or describing it.\n"
              'Return JSON {"explicit": "...", "paraphrase": "...", "implied": "..."}. JSON only.')
    x = ask_json(GEN_MODEL, prompt, want=dict, temperature=0.9)
    if not isinstance(x, dict):
        return []
    return [{"text": x[k].strip(), "tags": [k, e.kind], "target": e.unit, "entry": e.id, "family": e.family} for k in ("explicit", "paraphrase", "implied") if isinstance(x.get(k), str) and x[k].strip()]


def core_set(fam: str) -> list:
    prompt = (f"A developer on a team working on {fam.replace('-', ' ')} asks a coding agent for help in their repository. The agent can "
              "read and edit files and run shell commands, and that is all these requests need.\n"
              "Write 8 requests, one or two sentences each: 4 ordinary ones (fix a bug, refactor, add a test, explain code) and 4 "
              "lookalikes that mention a service, tool or platform by name (a CI system, a cloud, a tracker, a database...) but can "
              "still be done entirely by editing local files or running a local command (for example editing a workflow YAML).\n"
              'Return a JSON list of {"text": "...", "lookalike": true|false}. JSON only.')
    rows = ask_json(GEN_MODEL, prompt, temperature=0.9) or []
    return [{"text": r["text"].strip(), "tags": ["core", "lookalike" if r.get("lookalike") else "plain"], "target": None, "family": fam} for r in rows if isinstance(r, dict) and r.get("text")]


def multi_set(pair) -> list:
    a, b = pair
    prompt = (f"A developer works with a coding agent that has these two capabilities:\n- {a.name}: {a.description}\n- {b.name}: {b.description}\n\n"
              "Write ONE natural request (one or two sentences) that needs both of them to finish. Don't name either capability. "
              'Return JSON {"text": "..."}. JSON only.')
    x = ask_json(GEN_MODEL, prompt, want=dict)
    if not isinstance(x, dict) or not x.get("text"):
        return []
    return [{"text": x["text"].strip(), "tags": ["multi"], "targets": [a.unit, b.unit], "entries": [a.id, b.id], "family": a.family}]


def followup_set(e) -> list:
    prompt = (f"A developer works with a coding agent that has {KIND_TEXT[e.kind]}: {e.name}: {e.description}\n\n"
              "Write the agent's previous reply (two sentences, reporting work it just did that needed this) and the developer's short "
              "follow-up (under 12 words) that needs it again for something else, without naming it, e.g. 'now do the same for staging'.\n"
              'Return JSON {"previous": "...", "followup": "..."}. JSON only.')
    x = ask_json(GEN_MODEL, prompt, want=dict)
    if not isinstance(x, dict) or not x.get("followup") or not x.get("previous"):
        return []
    return [{"text": x["followup"].strip(), "previous": x["previous"].strip(), "tags": ["followup", e.kind], "target": e.unit, "entry": e.id, "family": e.family}]


def queries():
    rng = random.Random(SEED)
    entries = catalog.load()
    tg = targets(entries, rng)
    rows = [r for batch in pmap(query_set, tg) for r in batch]
    rows += [r for batch in pmap(core_set, catalog.FAMILIES) for r in batch]
    pairs = []
    for _ in range(30):
        a, b = rng.sample(tg, 2)
        if a.unit != b.unit and a.kind != b.kind:
            pairs.append((a, b))
    rows += [r for batch in pmap(multi_set, pairs) for r in batch]
    rows += [r for batch in pmap(followup_set, rng.sample(tg, min(25, len(tg)))) for r in batch]
    for i, r in enumerate(rows):
        r["id"] = f"g{i:04d}"
    write_jsonl(DATA / "queries_raw.jsonl", rows)
    print(f"queries: {len(rows)} from {len(tg)} targets")


# ---------------------------------------------------------------- judge


def judge():
    import rank

    raw = read_jsonl(DATA / "queries_raw.jsonl")
    entries = catalog.load()
    units = catalog.units(entries)
    bm = rank.Bm25(entries)
    t0 = time.time()
    local = rank.Route(entries, "local").batch(raw)
    print(f"judge: local router over {len(raw)} queries in {time.time() - t0:.0f}s", flush=True)
    # Verdicts are kept as they arrive, so a killed run resumes where it stopped.
    cache_path = DATA / "judge_cache.jsonl"
    cache = {(c["id"], c["model"]): c["verdict"] for c in read_jsonl(cache_path)}
    lock, done = threading.Lock(), [0]

    def describe(u):
        e = units[u][0]
        return f"{u} - " + (e.context if e.kind == "tool" else e.description)[:220]

    # BM25 here, on this thread: a SQLite connection stays on the one that made it.
    pools = [[u for u, _ in bm(r["text"], r.get("previous", "")).ranked[:5]] + lp.offered for r, lp in zip(raw, local)]

    def one(args):
        r, pool = args
        key = (r["id"], JUDGE_MODEL)
        if key in cache:
            return cache[key]
        want = r.get("targets") or ([r["target"]] if r.get("target") else [])
        cands = [u for u in dict.fromkeys(pool) if u not in want and u in units]
        convo = (f"Previous reply from the agent: {r['previous']}\n" if r.get("previous") else "") + f"Request: {r['text']}"
        if want:
            prompt = (f"A coding agent can read and edit files and run shell commands. It can also switch on extra capabilities.\n\n{convo}\n\n"
                      "Intended capabilities:\n" + "\n".join(f"- {describe(u)}" for u in want)
                      + "\n\nOther candidates:\n" + ("\n".join(f"- {describe(c)}" for c in cands) or "- (none)")
                      + "\n\nAnswer as JSON: {\"needs_intended\": true if the request genuinely needs the intended capabilities (it could not reasonably be done with files and a shell alone, and the intended ones fit), \"also_fine\": [ids of other candidates that would serve the request as well as an intended one]}. JSON only.")
        else:
            prompt = (f"A coding agent can read and edit files and run shell commands. It can also switch on extra capabilities.\n\n{convo}\n\n"
                      "Candidates:\n" + ("\n".join(f"- {describe(c)}" for c in cands) or "- (none)")
                      + "\n\nAnswer as JSON: {\"needed\": [ids of candidates the request clearly needs; empty if files and a shell suffice], \"also_fine\": [ids that would help without being needed]}. JSON only.")
        x = ask_json(JUDGE_MODEL, prompt, want=dict, temperature=0.0)
        x = x if isinstance(x, dict) else None
        with lock:
            with cache_path.open("a") as f:
                f.write(json.dumps({"id": r["id"], "model": JUDGE_MODEL, "verdict": x}) + "\n")
            done[0] += 1
            if done[0] % 25 == 0:
                print(f"judge: {done[0]} new verdicts, {time.time() - t0:.0f}s", flush=True)
        return x

    verdicts = pmap(one, list(zip(raw, pools)))
    out, dropped = [], {"no_verdict": 0, "not_needed": 0, "core_needs": 0}
    for r, v in zip(raw, verdicts):
        if v is None:
            dropped["no_verdict"] += 1
            continue
        want = r.get("targets") or ([r["target"]] if r.get("target") else [])
        fine = [u for u in v.get("also_fine") or [] if isinstance(u, str) and u in units]
        if want and not v.get("needs_intended"):
            dropped["not_needed"] += 1
            continue
        if not want and [u for u in v.get("needed") or [] if u in units]:
            dropped["core_needs"] += 1
            continue
        need = [[u] + [f for f in fine if f != u] for u in want] if len(want) == 1 else [[u] for u in want]
        row = {"id": r["id"], "text": r["text"], "need": need, "optional": [f for f in fine if f not in want], "tags": r["tags"], "family": r.get("family", ""), "source": "generated"}
        if r.get("previous"):
            row["previous"] = r["previous"]
        out.append(row)
    write_jsonl(DATA / "queries.jsonl", out)
    m = json.loads((DATA / "manifest.json").read_text()) if (DATA / "manifest.json").exists() else {}
    m.update({"judge_model": JUDGE_MODEL, "judged": len(raw), "kept": len(out), "dropped": dropped})
    (DATA / "manifest.json").write_text(json.dumps(m, indent=1) + "\n")
    print(f"judge: kept {len(out)} of {len(raw)}; dropped {dropped}")


def manifest():
    m = json.loads((DATA / "manifest.json").read_text()) if (DATA / "manifest.json").exists() else {}
    m.update({
        "generator_model": GEN_MODEL, "seed": SEED, "base": "local llama.cpp router (127.0.0.1:8000)",
        "skills": len(read_jsonl(DATA / "skills.jsonl")), "scripts": len(read_jsonl(DATA / "scripts.jsonl")),
        "queries_raw": len(read_jsonl(DATA / "queries_raw.jsonl")), "generated_at": time.strftime("%Y-%m-%d"),
    })
    (DATA / "manifest.json").write_text(json.dumps(m, indent=1) + "\n")


def main():
    global BASE, WORKERS
    ap = argparse.ArgumentParser()
    ap.add_argument("phase", choices=["all", "skills", "siblings", "scripts", "queries", "judge"])
    ap.add_argument("--base", default=BASE)
    ap.add_argument("--workers", type=int, default=WORKERS)
    a = ap.parse_args()
    BASE, WORKERS = a.base, a.workers
    phases = ["skills", "siblings", "scripts", "queries"] if a.phase == "all" else [a.phase]
    for p in phases:
        t0 = time.time()
        globals()[p]()
        print(f"  {p} took {time.time() - t0:.0f}s")
    manifest()


if __name__ == "__main__":
    main()
