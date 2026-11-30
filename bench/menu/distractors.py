"""Which distractor tools a menu-size arm shows (#438): the first N tools of
pool.json in a seeded order of whole servers.

The design choice a reader must know: servers are shuffled, not tools, since
people install servers; the last server taken is cut to land on N exactly.
With one seed the sets are nested (every tool shown at N is shown at any
larger N), so a bigger arm differs from a smaller one only by what it adds.
"""

import json
import random
from pathlib import Path

POOL = Path(__file__).resolve().parent / "pool.json"


def load(path: Path = POOL) -> dict:
    return json.loads(path.read_text())


def total(pool: dict) -> int:
    return sum(len(s["tools"]) for s in pool["servers"])


def order(pool: dict, seed: int) -> list:
    servers = list(pool["servers"])
    random.Random(seed).shuffle(servers)
    return servers


def select(pool: dict, size: int, seed: int) -> list:
    """[(server name, [tool, ...]), ...] holding `size` tools in all, in seed order."""
    out, left = [], size
    for s in order(pool, seed):
        if left <= 0:
            break
        tools = s["tools"][:left]
        out.append((s["name"], tools))
        left -= len(tools)
    return out


def description(pool: dict, server: str) -> str:
    return next((s["description"] for s in pool["servers"] if s["name"] == server), "")
