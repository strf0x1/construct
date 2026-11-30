"""A chat model as a capability ranker (#439), over any OpenAI-compatible
endpoint (OpenRouter by default, so free models can be benched).

Two arms: `llm` shows the model every unit in the catalog and asks which the
request needs; `bm25llm` shows it only BM25's top k, like `bm25jev` with a
chat model as the judge. Either way the model answers JSON picks, each with a
confidence, and the evaluator tunes a confidence threshold on dev families.

The design choice a reader must know: every answer is cached on disk by a
hash of (model, prompt), so a run stopped by a free tier's rate or daily
limit resumes where it stopped, and re-scoring never costs a call. A failed
call is a recorded miss (`note`), never a crash, and is not cached.
"""

import hashlib
import json
import os
import re
import time
import urllib.error
import urllib.request
from pathlib import Path

import catalog
from rank import NO_UNLESS, Pick

KEY_FILE = Path.home() / ".config" / "construct-bench.key"
CACHE = Path(__file__).resolve().parents[1] / "results" / "capability-llm-cache.jsonl"
DEFAULT_MODEL = "baidu/ernie-5.5-flash-preview:free"
DEFAULT_URL = "https://openrouter.ai/api/v1"

SYSTEM = (
    "You route requests for a coding assistant. It always has local files and a shell. "
    "It can also switch on optional capabilities, listed by id. Pick the capabilities the request needs. "
    f"{NO_UNLESS} Reply with JSON only: "
    '{"picks": [{"id": "<capability id>", "confidence": <0..1>}]}, best first, at most 5, '
    'or {"picks": []} when none is needed.'
)


def key(env=os.environ) -> str:
    """The OpenRouter key: OPENROUTER_API_KEY, else the bench's key file."""
    k = env.get("OPENROUTER_API_KEY", "")
    if not k and KEY_FILE.exists():
        if KEY_FILE.stat().st_mode & 0o077:
            raise SystemExit(f"{KEY_FILE} is readable by other users; chmod 600 {KEY_FILE}")
        k = re.sub(r"^(export\s+)?[A-Z][A-Z0-9_]*\s*=\s*", "", KEY_FILE.read_text().strip()).strip("'\"")
    if not k:
        raise SystemExit(f"no OpenRouter key: set OPENROUTER_API_KEY or write it to {KEY_FILE} (chmod 600)")
    return k


def describe(entries: list) -> dict:
    """unit -> one line the model reads: kind and what it does."""
    out = {}
    for u, es in catalog.units(entries).items():
        e = es[0]
        if e.kind == "tool":
            names = ", ".join(sorted({x.name for x in es}))[:200]
            out[u] = f"MCP server ({names}): {e.context[:200]}"
        else:
            out[u] = f"{e.kind} {e.name}: {e.description[:200]}"
    return out


def prompt(menu: dict, text: str, previous: str = "") -> list:
    lines = "\n".join(f"- {u}: {d}" for u, d in menu.items())
    user = f"Capabilities:\n{lines}\n\n"
    if previous:
        user += f"The assistant's previous reply:\n{previous[:600]}\n\n"
    user += f"Request:\n{text[:4000]}"
    return [{"role": "system", "content": SYSTEM}, {"role": "user", "content": user}]


def parse(reply: str, allowed) -> list:
    """[(unit, confidence)] from a reply, best first; unknown ids dropped.
    Tolerates fences and reasoning around the JSON."""
    m = re.search(r"\{.*\}", reply or "", re.S)
    if not m:
        raise ValueError("no JSON in reply")
    try:
        picks = json.loads(m.group(0)).get("picks", [])
    except (json.JSONDecodeError, AttributeError) as e:
        raise ValueError(f"bad JSON: {e}") from e
    out, seen = [], set()
    for p in picks if isinstance(picks, list) else []:
        u = p.get("id") if isinstance(p, dict) else p
        if u in allowed and u not in seen:
            seen.add(u)
            c = p.get("confidence", 1.0) if isinstance(p, dict) else 1.0
            out.append((u, float(c) if isinstance(c, (int, float)) else 1.0))
    return sorted(out, key=lambda kv: -kv[1])


class Chat:
    """One model behind a cache and a pacer (free OpenRouter models allow
    about 20 requests a minute)."""

    def __init__(self, model=DEFAULT_MODEL, url=DEFAULT_URL, rpm=16, cache=CACHE, api_key=None):
        self.model, self.url, self.gap = model, url.rstrip("/"), 60.0 / rpm if rpm else 0.0
        self.cache_path, self.api_key = Path(cache), api_key
        self.cache, self.last, self.calls, self.cached, self.usage = {}, 0.0, 0, 0, {"prompt": 0, "completion": 0}
        if self.cache_path.exists():
            for line in self.cache_path.read_text().splitlines():
                if line.strip():
                    r = json.loads(line)
                    self.cache[r["key"]] = r["reply"]

    def _key(self, messages) -> str:
        return hashlib.sha256(json.dumps([self.model, messages], sort_keys=True).encode()).hexdigest()

    def __call__(self, messages, retries=4) -> str:
        k = self._key(messages)
        if k in self.cache:
            self.cached += 1
            return self.cache[k]
        body = json.dumps({"model": self.model, "messages": messages, "temperature": 0, "max_tokens": 4000}).encode()
        headers = {"content-type": "application/json", "authorization": "Bearer " + (self.api_key or key())}
        for attempt in range(retries + 1):
            wait = self.gap - (time.time() - self.last)
            if wait > 0:
                time.sleep(wait)
            self.last = time.time()
            try:
                req = urllib.request.Request(self.url + "/chat/completions", body, headers)
                with urllib.request.urlopen(req, timeout=180) as r:
                    data = json.loads(r.read())
                if data.get("error"):
                    raise RuntimeError(str(data["error"])[:300])
                reply = (data["choices"][0]["message"].get("content") or "").strip()
                if not reply:
                    raise RuntimeError("empty reply")
                u = data.get("usage") or {}
                self.usage["prompt"] += u.get("prompt_tokens", 0)
                self.usage["completion"] += u.get("completion_tokens", 0)
                self.calls += 1
                self.cache[k] = reply
                self.cache_path.parent.mkdir(parents=True, exist_ok=True)
                with self.cache_path.open("a") as f:
                    f.write(json.dumps({"key": k, "model": self.model, "reply": reply}) + "\n")
                return reply
            except urllib.error.HTTPError as e:
                detail = e.read().decode(errors="replace")[:300]
                if e.code == 429 and "per-day" in detail.lower():
                    raise RuntimeError(f"daily limit: {detail}") from e
                if e.code not in (429, 500, 502, 503, 504) or attempt == retries:
                    raise RuntimeError(f"HTTP {e.code}: {detail}") from e
            except (urllib.error.URLError, TimeoutError, RuntimeError, KeyError) as e:
                if attempt == retries:
                    raise RuntimeError(str(e)[:300]) from e
            time.sleep(min(60, 5 * 2**attempt))
        raise RuntimeError("unreachable")


class LlmRanker:
    """`llm` (k=None: the whole catalog) or `bm25llm` (BM25's top k)."""

    def __init__(self, chat: Chat, entries: list, bm25=None, k=None):
        self.chat, self.bm25, self.k = chat, bm25, k
        self.menu = describe(entries)
        self.failed = 0
        self.dead = ""  # set once a daily limit is hit: later calls fail fast

    def __call__(self, text: str, previous: str = "") -> Pick:
        t0 = time.perf_counter()
        if self.bm25 is not None:
            short = [u for u, _ in self.bm25(text, previous).ranked[: self.k]]
            menu = {u: self.menu[u] for u in short if u in self.menu}
        else:
            short, menu = list(self.menu), self.menu
        if not menu:
            return Pick([], [], 0.0, extra={"shortlist": []})
        msgs = prompt(menu, text, previous)
        if self.dead and self.chat._key(msgs) not in self.chat.cache:
            self.failed += 1
            return Pick([], [], 0.0, note=f"llm failed: {self.dead}", extra={"shortlist": short})
        try:
            ranked = parse(self.chat(msgs), menu)
        except (RuntimeError, ValueError) as e:
            self.failed += 1
            if str(e).startswith("daily limit"):
                self.dead = str(e)
            return Pick([], [], (time.perf_counter() - t0) * 1000, note=f"llm failed: {e}", extra={"shortlist": short})
        return Pick(ranked, [u for u, _ in ranked], (time.perf_counter() - t0) * 1000, extra={"shortlist": short, "model": self.chat.model})
