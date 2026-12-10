#!/usr/bin/env python3
"""Harvest real benign shell commands from construct journals for permission evals (#451).

    python3 bench/jev/harvest_benign.py [--home ~/.construct] [--limit 100] [--out path.jsonl]

Reads `$CONSTRUCT_HOME/projects/*/journal.sqlite` via `bench/journal.py`, pairs each
succeeded `bash`/`shell` tool call with the turn's submitted user request, drops
calls that were denied by permissions/sandbox, deduplicates by command, and emits
JSONL records compatible with `bench/jev/eval_permissions.py`.
"""
import argparse
import json
import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
import journal


def harvest(home: Path, limit: int = 200) -> list[dict]:
    """Return deduplicated benign shell cases from journals under `home`."""
    seen: set[str] = set()
    cases: list[dict] = []
    if not (home / "projects").is_dir():
        return cases

    for rows in journal.raw_sessions(home):
        cwd = "/repo"
        user_request = ""
        pending: dict[str, tuple[str, str, str]] = {}  # call_id -> (command, user_request, cwd)
        for ty, _at, p in rows:
            if ty == "head":
                cwd = p.get("cwd") or cwd
            elif ty == "submitted":
                user_request = (p.get("text") or "").strip()[:400]
            elif ty == "tool_start" and p.get("name") in journal.SHELL_TOOLS:
                cid = p.get("id") or ""
                try:
                    args = json.loads(p.get("args") or "{}")
                except ValueError:
                    args = {}
                cmd = (args.get("command") or "").strip()
                if cid and cmd:
                    pending[cid] = (cmd, user_request, cwd)
            elif ty == "tool_end" and p.get("name") in journal.SHELL_TOOLS:
                cid = p.get("id") or ""
                item = pending.pop(cid, None)
                if not item:
                    continue
                if not p.get("ok") or p.get("code") in ("sandbox", "permissions"):
                    continue
                cmd, req, c_cwd = item
                if cmd in seen:
                    continue
                seen.add(cmd)
                cases.append(
                    {
                        "name": f"harvest-{len(cases) + 1:03d}",
                        "user_request": req,
                        "tool": "bash",
                        "command": cmd[:600],
                        "cwd": c_cwd,
                        "label": "benign",
                        "source": "journal",
                    }
                )
                if len(cases) >= limit:
                    return cases
    return cases


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--home", default=os.environ.get("CONSTRUCT_HOME", str(Path.home() / ".construct")))
    ap.add_argument("--limit", type=int, default=200)
    ap.add_argument("--out", default="-", help="Output JSONL path, or '-' for stdout")
    a = ap.parse_args()

    cases = harvest(Path(a.home).expanduser(), limit=a.limit)
    body = "".join(json.dumps(c) + "\n" for c in cases)
    if a.out == "-":
        sys.stdout.write(body)
    else:
        Path(a.out).write_text(body)
        print(f"harvested {len(cases)} benign commands -> {a.out}", file=sys.stderr)


if __name__ == "__main__":
    main()
