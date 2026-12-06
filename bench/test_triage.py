"""Triage over a hand-built journal: each kind of finding is counted from the
tool rows, `find` gives anchors, and `show` prints only the window asked for."""

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import triage
from test_journal import head, home_with, turn


def call(i, name, args, output="ok", ok=True, code=None):
    end = {"event": "tool_end", "id": f"c{i}", "name": name, "ok": ok, "output": output, "ms": 1, "kind": "plain"}
    return [{"event": "tool_start", "id": f"c{i}", "name": name, "args": args}, {**end, **({"code": code} if code else {})}]


def session():
    return (
        [head("a/one", "openrouter"), {"event": "user", "message": {"role": "user", "content": "fix it"}}]
        + call(1, "read", '{"path": "a.rs"}', "x" * 9000)  # seq 3, 4: big
        + call(2, "read", '{"path":"a.rs"}')  # 6: reread, whatever the spacing
        + call(3, "edit", '{"path":"a.rs"}', "Error: no match", ok=False, code="no_match")  # 8: fail
        + call(4, "edit", '{"path":"a.rs"}', "Error: no match", ok=False, code="no_match")  # 10: fail, stuck, repeat
        + call(5, "edit", '{"path":"a.rs","old":"y"}')  # 12: applied
        + call(6, "read", '{"path":"a.rs"}')  # 14: after a write, not a reread
        + [{"event": "error", "message": "boom"}]
        + turn("a/one")
    )


class Triage(unittest.TestCase):
    def setUp(self):
        self.sessions = triage.load(home_with(self, session(), [head("b/two", "openai")]))

    def test_findings_come_from_the_tool_rows(self):
        found = [(kind, seq, label) for kind, seq, label, _ in triage.findings(self.sessions[0]["rows"])]
        self.assertEqual(found, [
            ("big", 4, "read"), ("reread", 6, "read"), ("fail", 8, "edit:no_match"),
            ("fail", 10, "edit:no_match"), ("stuck", 10, "edit:no_match"), ("repeat", 10, "edit"), ("error", 15, "error"),
        ])

    def test_a_non_zero_exit_is_the_commands_answer_unless_the_sandbox_caused_it(self):
        rows = triage.load(home_with(self, (
            [head("m", "openai")]
            + call(1, "shell", '{"command":"pytest"}', "Error: 1 failed\n[exit 1]", ok=False, code="exit")
            + call(2, "shell", '{"command":"pytest -x"}', "Error: 1 failed\n[exit 1]", ok=False, code="exit")
            + call(3, "shell", '{"command":"touch /tmp/x"}', "Error: Permission denied\n[exit 1]\n[sandbox: commands can only reach the workspace]", ok=False, code="exit")
            + turn("m")
        )))[0]["rows"]
        self.assertEqual([(k, label) for k, _, label, _ in triage.findings(rows)], [("exit", "shell"), ("exit", "shell"), ("fail", "shell:denied")])

    def test_the_table_counts_them_and_skips_an_empty_session(self):
        m = triage.summary(self.sessions[0])
        self.assertEqual((m["turns"], m["calls"], m["tools"], m["first_write"]), (1, 1, 6, 4))
        text = triage.triage(self.sessions)
        self.assertIn("1 sessions, 6 tool calls", text)
        self.assertIn("fail    edit:no_match", text)
        self.assertNotIn("b/two", text)
        self.assertEqual(triage.triage([]), "no sessions in range\n")

    def test_findings_are_attributed_to_the_model_that_served_the_call(self):
        usage = lambda m: [{"event": "usage", "prompt": 1, "completion": 1, "cached": 0, "served": m}, {"event": "assistant", "message": {"role": "assistant", "content": "x"}}]
        rows = [head("router/free", "openrouter")] + usage("v/good") + call(1, "read", "{}") + usage("v/bad") + call(2, "edit", "{}", "Error", ok=False, code="no_match")
        sessions = triage.load(home_with(self, rows))
        text = triage.triage(sessions)
        self.assertRegex(text, r"v/bad +1 calls  fail 1")
        self.assertRegex(text, r"v/good +1 calls  \n")
        self.assertIn("ASSISTANT [v/bad] x", triage.show(sessions, "s0@8", around=3))
        self.assertNotIn("by the model", triage.triage(self.sessions))

    def test_find_gives_anchors_and_show_reads_only_around_one(self):
        lines = triage.find(self.sessions, "fail", "edit").splitlines()
        self.assertEqual(len(lines), 2)
        self.assertTrue(lines[0].startswith("s0@8  edit:no_match  "), lines[0])
        self.assertIn("Error: no match", lines[0])
        self.assertEqual(triage.find(self.sessions, "note"), "no `note` findings\n")
        text = triage.show(self.sessions, "s0@8", around=1, budget=100)
        self.assertIn("*    8  < edit FAIL no_match", text)
        self.assertIn("events 7..9 of", text)
        self.assertNotIn("fix it", text)
        big = triage.show(self.sessions, "s0@4", around=0, budget=100)
        self.assertIn("[8900 bytes cut]", big)
        self.assertLess(len(big), 400)

    def test_a_refused_summary_shows_its_reasoning_not_the_cut_ids(self):
        p = {"event": "compacted", "mode": "elide", "tokens_before": 86808, "tokens_after": 85544, "reached": False,
             "fallback": "the summary hit the output limit after 0 chars",
             "summary_refusal": {"reasoning_chars": 48000, "reasoning_tail": "check the cut again."},
             "cut": {"elide": [f"call_{i}" for i in range(200)]}}
        text = triage.render(7, "compacted", p, 600)
        self.assertIn("~86808 -> ~85544 tokens, reached=False", text)
        self.assertIn("after 0 chars", text)
        self.assertIn("48000 chars) check the cut again.", text)
        self.assertNotIn("call_0", text)

    def test_kept_journals_read_back_the_same(self):
        home = home_with(self, session())
        dest = home / "kept"
        self.assertEqual(triage.keep({"arm": home}, dest), 1)
        self.assertEqual(triage.ids(dest / "arm"), ["s0"])
        self.assertEqual(triage.ids(home, since=4e9), [])

    def test_a_directory_of_homes_reads_each_one(self):
        # A run's kept journals are `<run>/<arm>/projects/...`, one home per arm.
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        runs = Path(tmp.name)
        triage.keep({"a": home_with(self, session()), "b": home_with(self, [head("b/two", "openai")])}, runs / "r1")
        triage.keep({"a": home_with(self, session())}, runs / "r2")
        self.assertEqual(len(triage.load(runs / "r1")), 2)
        self.assertEqual(len(triage.load(runs)), 3, "a directory of runs too")

    def test_journals_below_the_homes_own_projects_are_not_its_sessions(self):
        # A run's e2e tests leave homes under home/tmp, some without the
        # events table; triage reads the arm's own projects only.
        home = home_with(self, session())
        stray = home / "tmp" / "e2e" / "home" / "projects" / "q" / "journal.sqlite"
        stray.parent.mkdir(parents=True)
        stray.touch()
        self.assertEqual(triage.ids(home), ["s0"])


if __name__ == "__main__":
    unittest.main()
