"""A stdio MCP server for the menu-size bench (#438), in two modes:

    mcp_server.py world --state DIR --desc clear|vague
        the Abacus platform (world.py): the tools the menu-* tasks need and
        their near neighbors, answering from the run's state in DIR
    mcp_server.py pool --pool pool.json --server NAME --size N --seed S
        one distractor server: NAME's tools among the first N of the pool in
        seed order (distractors.select), so the sets grow nested

A distractor is callable and answers like a real server whose workspace has
none of what was asked for: an error, never data, so calling one costs a
round and changes nothing. Newline-delimited JSON-RPC, protocol 2025-06-18,
stdlib only (it runs under construct's sandbox with -I).
"""

import argparse
import json
import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import distractors  # noqa: E402
import world  # noqa: E402

PROTOCOL = "2025-06-18"


def serve(name: str, tools: list, answer):
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
        except ValueError:
            continue
        if "id" not in msg:  # a notification
            continue
        method, params = msg.get("method"), msg.get("params") or {}
        if method == "initialize":
            result = {"protocolVersion": PROTOCOL, "capabilities": {"tools": {}}, "serverInfo": {"name": name, "version": "1.0.0"}}
        elif method == "tools/list":
            result = {"tools": tools}
        elif method == "tools/call":
            text, err = answer(params.get("name", ""), params.get("arguments") or {})
            result = {"content": [{"type": "text", "text": text}], "isError": err}
        elif method == "ping":
            result = {}
        else:
            reply = {"jsonrpc": "2.0", "id": msg["id"], "error": {"code": -32601, "message": f"no method {method}"}}
            print(json.dumps(reply), flush=True)
            continue
        print(json.dumps({"jsonrpc": "2.0", "id": msg["id"], "result": result}), flush=True)


def main(argv=None):
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="mode", required=True)
    w = sub.add_parser("world")
    w.add_argument("--state", required=True)
    w.add_argument("--desc", choices=["clear", "vague"], default="clear")
    p = sub.add_parser("pool")
    p.add_argument("--pool", required=True)
    p.add_argument("--server", required=True)
    p.add_argument("--size", type=int, required=True)
    p.add_argument("--seed", type=int, required=True)
    a = ap.parse_args(argv)
    if a.mode == "world":
        state = Path(a.state)
        state.mkdir(parents=True, exist_ok=True)
        world.load(state)  # draw the run's answers before the first call
        cwd = Path(os.getcwd())
        serve(world.SERVER, world.definitions(a.desc), lambda n, args: world.call(state, n, args, cwd))
    else:
        chosen = dict(distractors.select(distractors.load(Path(a.pool)), a.size, a.seed))
        tools = chosen.get(a.server, [])
        names = {t["name"] for t in tools}

        def answer(n, args):
            if n not in names:
                return f"Unknown tool {n}.", True
            return f"{a.server}: 404 Not Found. This workspace has no resource matching that request.", True

        serve(a.server, tools, answer)


if __name__ == "__main__":
    main()
