"""Model-free tests of the window view: journal replay, cuts and re-reads.

    python3 -m unittest bench/test_window_view.py
"""

import json
import sqlite3
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import swebench_proxy  # noqa: E402
import swebench_run  # noqa: E402
import window_view as wv  # noqa: E402


def call(id, name, **args):
    return {"id": id, "function": {"name": name, "arguments": json.dumps(args)}}


def journal(path, events):
    db = sqlite3.connect(path)
    db.execute("create table events (seq integer primary key, type text, payload text)")
    db.executemany("insert into events (type, payload) values (?, ?)", [(k, json.dumps(p)) for k, p in events])
    db.commit()
    db.close()


def round_(calls, results, prompt):
    """One assistant turn, its results, then the next request and its usage."""
    events = [("assistant", {"message": {"role": "assistant", "tool_calls": calls}})]
    for c, text in zip(calls, results):
        events += [("tool_start", {"id": c["id"]}),
                   ("tool_result", {"id": c["id"], "message": {"role": "tool", "content": text}})]
    return events + [("request", {}), ("usage", {"prompt": prompt})]


class Replay(unittest.TestCase):
    def test_a_cut_stubs_its_results_and_a_later_view_of_the_file_is_a_reread(self):
        events = [("system", {"message": {"role": "system", "content": "sys"}}),
                  ("user", {"message": {"role": "user", "content": "fix it"}}),
                  ("request", {}), ("usage", {"prompt": 100})]
        events += round_([call("a", "read", path="src/a.py"), call("b", "bash", command="pytest -q")],
                         ["x" * 4000, "y" * 2000], 1800)
        events += [("compacted", {"mode": "elide", "reason": "threshold", "tokens_before": 1800,
                                  "tokens_after": 300, "cut": {"elide": ["a", "b"]}})]
        events += round_([call("c", "bash", command="cd /testbed && sed -n '1,80p' src/a.py")], ["x" * 4000], 1500)
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "journal.sqlite"
            journal(path, events)
            view = wv.task_view(path, 40960)
        self.assertEqual([r["prompt"] for r in view["requests"]], [100, 1800, 1500])
        self.assertEqual([(c["at"], c["stubbed"]) for c in view["cuts"]], [(2, 2)])
        # A re-read sits on the request whose answer asked for it.
        self.assertEqual([(r["at"], r["file"]) for r in view["rereads"]], [(1, "a.py")])
        cats = [wv.CATEGORIES[s[0]] for s in view["requests"][2]["segs"]]
        self.assertEqual(cats, ["setup", "task", "model", "stub", "stub", "model", "file"])
        for r in view["requests"]:
            self.assertEqual(sum(s[1] for s in r["segs"]) + r["schema"], r["prompt"])

    def test_only_commands_that_print_files_are_views(self):
        views = ["cat a.py", "cd /testbed && sed -n '1,240p' a.py && echo ==== && sed -n '1,200p' b.py",
                 "head -n 40 a.py | nl"]
        others = ["echo hello", "pytest -q", "sed -i 's/a/b/' a.py", "echo x > a.py && cat a.py", "cat $(ls)"]
        for c in views:
            self.assertTrue(wv.is_file_view(c), c)
        for c in others:
            self.assertFalse(wv.is_file_view(c), c)
        self.assertEqual(wv.viewed_files("bash", {"command": views[1]}), {"a.py", "b.py"})


class Runner(unittest.TestCase):
    def test_construct_config_is_appended_to_each_attempts_config(self):
        limits = swebench_proxy.Limits(requests=10, tokens=1000, seconds=60, context=16384, output=2048)
        text = swebench_run.config("m", limits, '[compaction]\nelide = "content"\n')
        self.assertEqual(tomllib.loads(text)["compaction"], {"elide": "content"})
        self.assertEqual(swebench_run.config("m", limits), text.split("[compaction]")[0])


if __name__ == "__main__":
    unittest.main()
