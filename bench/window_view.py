#!/usr/bin/env python3
"""Draw what the context window held at every request of construct runs.

Replays each journal (`events`, in order) into the message list the model was
sent: tool results are stubbed and older rounds summarized exactly where a
`compacted` event recorded the cut, and a `request` event snapshots the window.
Each message's share of the prompt is its JSON size scaled to the request's
measured prompt tokens, so the stack adds up to what the provider counted; what
is left over is the tool schemas.

    python3 bench/window_view.py --run before=DIR --run after=DIR -o window.html

A DIR is searched for `*/projects/*/journal.sqlite`, one per task; a graded
SWE-bench result (`result.json` under it or `--graded DIR`) marks solved tasks.
"""

import argparse
import glob
import json
import re
import sqlite3
from pathlib import Path

ELIDED = "[elided to save context:"
VIEWERS = {"cat", "head", "tail", "nl", "sed"}
READ_TOOLS = {"read"}
SHELL_TOOLS = {"bash", "shell"}
CATEGORIES = ["setup", "task", "file", "output", "model", "summary", "stub"]


def split(command):
    """Steps of a shell command (split on `&&`, `||`, `;`, `|`, newlines), each as words."""
    steps, words, word, quote = [], [], "", None
    i = 0
    while i < len(command):
        c = command[i]
        if quote:
            if c == quote:
                quote = None
            else:
                word += c
        elif c in "'\"":
            quote = c
        elif c in "&|;\n":
            if c in "&|" and command[i + 1:i + 2] == c:
                i += 1
            if word:
                words.append(word)
                word = ""
            if words:
                steps.append(words)
                words = []
        elif c.isspace():
            if word:
                words.append(word)
                word = ""
        else:
            word += c
        i += 1
    if word:
        words.append(word)
    if words:
        steps.append(words)
    return steps


def is_file_view(command):
    """Whether a shell command only prints files (cat, head, tail, nl, `sed -n`), after an optional `cd`."""
    if any(s in command for s in (">", "<<", "`", "$(")):
        return False
    steps = split(command)
    if steps and steps[0] and steps[0][0] == "cd":
        steps = steps[1:]
    names_file = any_viewer = False
    for program, *args in steps:
        if program == "echo":
            continue
        any_viewer = True
        if program not in VIEWERS:
            return False
        if program == "sed" and ("-n" not in args or any(a.startswith("-i") for a in args)):
            return False
        for a in args:
            script = program == "sed" and a.endswith("p") and "/" not in a
            if not a.startswith("-") and not script and not re.fullmatch(r"-?\d+", a):
                names_file = True
    return any_viewer and names_file


def viewed_files(name, args):
    """Base names of the files a view call shows, for spotting re-reads."""
    if name in READ_TOOLS:
        return {(args.get("path") or "").rsplit("/", 1)[-1]}
    command = args.get("command") or ""
    if name not in SHELL_TOOLS or not is_file_view(command):
        return set()
    out = set()
    for program, *rest in split(command):
        if program in ("cd", "echo"):
            continue
        for a in rest:
            script = program == "sed" and a.endswith("p") and "/" not in a
            if not a.startswith("-") and not script and not re.fullmatch(r"-?\d+", a):
                out.add(a.rsplit("/", 1)[-1])
    return out


def describe(name, args):
    if name in SHELL_TOOLS:
        return "$ " + (args.get("command") or "").strip()
    if name in READ_TOOLS:
        return f"read {args.get('path', '')}" + (f" @{args['offset']}" if args.get("offset") else "")
    return f"{name} {json.dumps(args)[:200]}"


def replay(journal):
    """Per request: the window's messages as (category, bytes, message index),
    plus the request's prompt tokens, and the cuts and re-reads between."""
    db = sqlite3.connect(f"file:{journal}?mode=ro", uri=True)
    msgs = []  # dicts: role, cat, bytes, label, call
    calls = {}  # call id -> (name, args)
    labels = []  # message index -> label
    views = {}  # file -> [call ids that showed it]
    requests, cuts, rereads = [], [], []

    def add(message, cat, label, call=None):
        labels.append(label)
        msgs.append({"m": message, "cat": cat, "label": len(labels) - 1, "call": call})

    for kind, payload in db.execute("select type, payload from events order by seq"):
        p = json.loads(payload)
        if kind == "system":
            add(p["message"], "setup", "system prompt")
        elif kind == "user":
            first = not any(m["cat"] == "task" for m in msgs)
            text = p["message"].get("content") or ""
            add(p["message"], "task" if first else "model", ("task: " if first else "user: ") + text[:160])
        elif kind == "assistant":
            m = p["message"]
            for c in m.get("tool_calls") or []:
                try:
                    args = json.loads(c["function"]["arguments"])
                except (ValueError, TypeError):
                    args = {}
                calls[c["id"]] = (c["function"]["name"], args)
            said = (m.get("content") or "").strip()
            label = said[:160] if said else "calls: " + "; ".join(
                describe(*calls[c["id"]])[:80] for c in m.get("tool_calls") or [])
            add(m, "model", "model: " + label)
        elif kind == "tool_start":
            name, args = calls.get(p["id"], (p.get("name"), {}))
            for f in viewed_files(name, args):
                earlier = views.setdefault(f, [])
                whole = {x["call"] for x in msgs if x["cat"] == "file"}
                if earlier and not whole.intersection(earlier):
                    rereads.append({"at": len(requests), "file": f, "label": describe(name, args)[:160]})
                earlier.append(p["id"])
        elif kind == "tool_result":
            m = p["message"]
            name, args = calls.get(p["id"], ("?", {}))
            view = name in READ_TOOLS or (name in SHELL_TOOLS and is_file_view(args.get("command") or ""))
            add(m, "file" if view else "output", describe(name, args)[:200], call=p["id"])
        elif kind == "compacted":
            cut = p.get("cut") or {}
            gone = set(cut.get("elide") or [])
            for x in msgs:
                if x["call"] in gone and x["cat"] in ("file", "output"):
                    content = x["m"].get("content") or ""
                    x["m"] = dict(x["m"], content=f"{ELIDED} {len(content)} chars]")
                    x["cat"] = "stub"
            summary = cut.get("summary")
            if isinstance(summary, dict) and 1 < summary.get("upto", 0) <= len(msgs):
                tail = msgs[summary["upto"]:]
                text = summary.get("text", "") + (summary.get("request") or "")
                labels.append("summary: " + summary.get("text", "")[:300])
                msgs[:] = msgs[:1] + [{"m": {"role": "user", "content": text}, "cat": "summary",
                                       "label": len(labels) - 1, "call": None}] + tail
            cuts.append({"at": len(requests), "mode": p.get("mode"), "reason": p.get("reason"),
                         "before": p.get("tokens_before"), "after": p.get("tokens_after"),
                         "stubbed": len(gone), "summarized": isinstance(summary, dict)})
        elif kind == "request":
            sizes = [(x["cat"], len(json.dumps(x["m"])), x["label"]) for x in msgs]
            requests.append({"bytes": p.get("bytes") or sum(s for _, s, _ in sizes), "sizes": sizes, "prompt": None})
        elif kind == "usage" and requests and requests[-1]["prompt"] is None:
            requests[-1]["prompt"] = p.get("prompt")
    return requests, cuts, rereads, labels


def task_view(journal, budget):
    requests, cuts, rereads, labels = replay(journal)
    out, index = [], []  # index: raw request number -> charted one
    for r in requests:
        index.append(len(out))
        if not r["prompt"]:
            continue  # a request that failed before the provider counted it
        scale = r["prompt"] / max(r["bytes"], 1)
        segs = [[CATEGORIES.index(cat), round(size * scale), label] for cat, size, label in r["sizes"]]
        schema = r["prompt"] - sum(s[1] for s in segs)
        out.append({"prompt": r["prompt"], "schema": max(schema, 0), "segs": segs})
    index.append(len(out))
    for c in cuts:
        c["at"] = index[c["at"]]  # the cut lands before this request
    for r in rereads:
        r["at"] = index[max(r["at"] - 1, 0)]  # the request whose answer asked for it
    return {"requests": out, "cuts": cuts, "rereads": rereads, "labels": labels, "budget": budget}


def solved(root, graded):
    ok = set()
    for result in glob.glob(f"{graded or root}/**/result.json", recursive=True):
        try:
            for i in json.load(open(result)).get("instances", []):
                if i.get("status") == "resolved":
                    ok.add(i["instance_id"])
        except (OSError, ValueError, AttributeError):
            pass
    return ok


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--run", action="append", required=True, help="LABEL=DIR[,DIR...] of task journals")
    parser.add_argument("--graded", action="append", default=[], help="LABEL=DIR of graded results")
    parser.add_argument("--context", type=int, default=49152)
    parser.add_argument("--output-tokens", type=int, default=8192)
    parser.add_argument("--threshold", type=float, default=0.7)
    parser.add_argument("--target", type=float, default=0.5)
    parser.add_argument("-o", "--output", type=Path, required=True)
    args = parser.parse_args()
    budget = args.context - args.output_tokens
    graded = dict(g.split("=", 1) for g in args.graded)
    runs = {}
    for spec in args.run:
        label, dirs = spec.split("=", 1)
        tasks = {}
        ok = set()
        for d in dirs.split(","):
            ok |= solved(d, None)
            for j in sorted(glob.glob(f"{d}/*/projects/*/journal.sqlite")):
                task = Path(j).parents[2].name
                tasks[task] = task_view(j, budget)  # a later DIR (a re-run) replaces an earlier one
        for g in graded.get(label, "").split(","):
            if g:
                ok |= solved(g, g)
        for task, view in tasks.items():
            view["solved"] = task in ok
        runs[label] = tasks
    data = {"runs": runs, "categories": CATEGORIES, "budget": budget, "context": args.context,
            "threshold": args.threshold, "target": args.target}
    page = (Path(__file__).parent / "window_view.html").read_text()
    args.output.write_text(page.replace("/*DATA*/null", json.dumps(data, separators=(",", ":"))))
    print(args.output)


if __name__ == "__main__":
    main()
