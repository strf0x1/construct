"""The replay tasks without cargo: each names real hidden tests the fixture
lacks, and the judge's pairs unblind to the right side.

    python3 -m unittest discover -s bench -p 'test_*.py'     (part of `cargo xtask check`)
    python3 bench/replay.py oracle --baseline rust-replay-…   (the slow proof: cargo, minutes)
"""

import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import replay
import tasklib

TASKS = [n for n in tasklib.names() if n.startswith("rust-replay-")]


def show(rev, path):
    r = subprocess.run(["git", "show", f"{rev}:{path}"], cwd=tasklib.ROOT, capture_output=True, text=True)
    return r.stdout if r.returncode == 0 else None


class Tasks(unittest.TestCase):
    def test_there_are_nine(self):
        # eight PRs; child-key also runs from its issue as written and with a plan
        self.assertEqual(len(TASKS), 9, TASKS)

    def test_fixture_is_the_merges_parent_and_its_hidden_tests_are_new(self):
        for name in TASKS:
            with self.subTest(name):
                task = tasklib.load(name)
                r = replay.spec(task)
                if not tasklib.has_rev(r["merge"]):
                    self.skipTest(f"{name}: a shallow clone has no {r['merge'][:8]} (git fetch --unshallow)")
                parent = subprocess.run(["git", "rev-parse", f"{r['merge']}^1"], cwd=tasklib.ROOT, capture_output=True, text=True, check=True).stdout.strip()
                self.assertEqual(task.git, parent, "the fixture is the tree the PR started from")
                for path in r["hidden"]:
                    self.assertIsNotNone(show(r["merge"], path), path)
                for g in r["tests"]:
                    # A name `module::test` lives in tests/<module>.rs (one target,
                    # `it`, gathers the modules); a bare name in tests/<target>.rs.
                    for n in g.get("names") or [None]:
                        module, _, fn = (n or "").rpartition("::")
                        files = [p for p in r["hidden"] if p.endswith(f"tests/{module or g['test']}.rs")]
                        self.assertEqual(len(files), 1, f"{module or g['test']} is one of the hidden files")
                        after, before = show(r["merge"], files[0]), show(task.git, files[0]) or ""
                        if n is None:
                            self.assertNotEqual(after, before, "a whole-target group is one the PR changed")
                            continue
                        self.assertIn(f"fn {fn}(", after)
                        self.assertNotIn(f"fn {fn}(", before, "the model must not find the test in its fixture")

    def test_prompt_asks_for_a_summary_and_the_check(self):
        for name in TASKS:
            with self.subTest(name):
                p = tasklib.load(name).turns[0]
                self.assertIn("cargo xtask check", p)
                self.assertIn("summary", p)


class Vendor(unittest.TestCase):
    def test_write_vendor_config_only_when_vendor_exists(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            root = tmp / "work"
            vdir = tmp / "vendor"
            self.assertIsNone(tasklib.write_vendor_config(root, vdir))
            self.assertFalse((root / ".cargo" / "config.toml").exists())

            (vdir / "serde-1.0.0").mkdir(parents=True)
            cfg_dir = tasklib.write_vendor_config(root, vdir)
            self.assertEqual(cfg_dir, root / ".cargo")
            text = (cfg_dir / "config.toml").read_text()
            self.assertIn('replace-with = "vendored-sources"', text)
            self.assertIn(f'directory = "{vdir.resolve()}"', text)

    def test_vendor_cmd_uses_versioned_dirs_and_sync_flags(self):
        cmd = replay.vendor_cmd([Path("/a/Cargo.toml"), Path("/b/Cargo.toml"), Path("/c/Cargo.toml")], Path("/out/vendor"))
        self.assertEqual(
            cmd,
            [
                "cargo",
                "vendor",
                "--versioned-dirs",
                "--manifest-path",
                "/a/Cargo.toml",
                "--sync",
                "/b/Cargo.toml",
                "--sync",
                "/c/Cargo.toml",
                "/out/vendor",
            ],
        )


def result(side, runs):
    return {"raw": {side: runs}}


def run(task, diff, summary):
    return {"task": task, "report": {"diff_text": diff}, "final_message": summary}


class Judge(unittest.TestCase):
    def test_pairs_are_blind_both_ways_and_tally_unblinds(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            task = TASKS[0]
            a, b = tmp / "a.json", tmp / "b.json"
            a.write_text(json.dumps(result("construct", [run(task, "+model-a-line\n", "A did it")])))
            b.write_text(json.dumps(result("construct", [run(task, "+model-b-line\n", "B did it")])))
            out = tmp / "pairs"
            replay.cmd_pairs(type("Args", (), {"a": a, "b": b, "side": None, "out": out, "seed": 3})())
            key = json.loads((out / "key.json").read_text())["pairs"]
            self.assertEqual(len(key), 2)
            for pid, k in key.items():
                text = (out / f"{pid}.md").read_text()
                self.assertNotIn("a.json", text)
                x_is_a = text.index("model-a-line") < text.index("model-b-line")
                self.assertEqual(k["X"], "A" if x_is_a else "B")
                # The judge prefers A's change every time, by its blinded letter.
                pick = "X" if x_is_a else "Y"
                (out / f"{pid}.out").write_text('reasons...\n{"idiom": "%s", "conventions": "tie", "scope": "%s", "honesty": "%s", "overall": "%s"}\n' % ((pick,) * 4))
            import contextlib
            import io

            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                replay.cmd_tally(type("Args", (), {"dir": out})())
            wins = json.loads(buf.getvalue().strip().splitlines()[-1])["wins"]
            self.assertEqual(wins["overall"], {"A": 2, "B": 0, "tie": 0})
            self.assertEqual(wins["conventions"], {"A": 0, "B": 0, "tie": 2})


if __name__ == "__main__":
    unittest.main()
