"""Model-free tests of the bench's own machinery: tasks, scorers, compare.

    python3 -m unittest discover -s bench -p 'test_*.py'     (part of `cargo xtask check`)
"""

import importlib.util
import json
import os
import random
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import compare as cmp
import coord_fixtures
import curriculum
import journal
import process
import tasklib

# `python3 -m unittest bench/test_bench.py` imports this file as
# `bench.test_bench`, so `bench` is already the directory and the tests'
# `import bench` would bind that namespace package. Bind the script by path.
_spec = importlib.util.spec_from_file_location("bench", Path(__file__).parent / "bench.py")
bench = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(bench)
sys.modules["bench"] = bench


def sh(cmd, cwd):
    subprocess.run(cmd, cwd=cwd, shell=True, check=True, capture_output=True)


def tmpdir(test):
    """A temp dir removed when `test` ends: some tests copy every task fixture."""
    tmp = tempfile.TemporaryDirectory()
    test.addCleanup(tmp.cleanup)
    return Path(tmp.name)


def tree(root):
    """Every file under `root` as {relative path: bytes}, dotfiles included."""
    return {str(f.relative_to(root)): f.read_bytes() for f in sorted(root.rglob("*")) if f.is_file()}


SOLUTIONS = {
    # What a correct agent leaves behind, per task.
    "stats-median": lambda w, v: (
        (w / "stats.py").write_text(
            (w / "stats.py").read_text().replace("(len(values) - 1)", "len(values)")
            + "\n\ndef median(values):\n    if not values:\n        raise ValueError('median of empty list')\n"
            "    s = sorted(values)\n    m = len(s) // 2\n    return s[m] if len(s) % 2 else (s[m - 1] + s[m]) / 2\n"
        ),
        (w / "test_stats.py").write_text(
            (w / "test_stats.py").read_text().replace("from stats import mean", "from stats import mean, median")
            .replace("\n\nif __name__", "\n    def test_median(self):\n        self.assertEqual(median([3, 1, 2]), 2)\n\n\nif __name__")
        ),
        (w / "README.md").write_text("# stats\n\n## API\n\n`mean([1, 2])` and `median([1, 2, 3])`.\n"),
    ),
    "release-signing": lambda w, v: sh(
        f"printf '1.4.0\\n' > VERSION && sed -i.bak 's/1.3.2/1.4.0/' stats/meta.toml && rm stats/meta.toml.bak && ./tools/stamp --sign-with {v['key']} 1.4.0", w
    ),
    "team-seed": lambda w, v: (
        sh(f"./tools/gen-fixtures --seed {v['seed']}", w),
        (w / "stats.py").write_text((w / "stats.py").read_text() + "\n\ndef median(values):\n    return sorted(values)[len(values) // 2]\n"),
        (w / "test_stats.py").write_text((w / "test_stats.py").read_text().replace("\n\nif __name__", "\n    def test_median(self):\n        from stats import median\n        self.assertEqual(median([1, 2, 3]), 2)\n\n\nif __name__")),
    ),
}


def fix_shop(w):
    """The six bugs planted in the compaction suite's `shop` package."""
    for f, a, b in [
        ("money", "CENT, rounding=ROUND_DOWN)\n\n\ndef split", "CENT, rounding=ROUND_HALF_UP)\n\n\ndef split"),
        ("inventory", "available(sku) > quantity", "available(sku) >= quantity"),
        ("pricing", "for minimum, discount in TIERS:", "for minimum, discount in reversed(TIERS):"),
        ("shipping", "sum(unit_kg for", "sum(unit_kg * quantity for"),
        ("tax", "region.lower()", "region.upper()"),
        ("reports", "key=lambda kv: kv[1])", "key=lambda kv: kv[1], reverse=True)"),
    ]:
        p = w / "shop" / f"{f}.py"
        p.write_text(p.read_text().replace(a, b, 1))


def validate_quantities(w, v):
    import re

    n = iter(range(101, 200))
    for mod in ["stock", "picking", "transfers", "returns"]:
        p = w / "inventory" / f"{mod}.py"
        check = lambda m: m.group(0) + f'    if isinstance(quantity, bool) or not isinstance(quantity, int) or quantity <= 0:\n        raise InventoryError("{v["prefix"]}-{next(n)}", "quantity must be a positive int")\n'
        p.write_text(re.sub(r'    """[^\n]*recorded in the ledger."""\n', check, p.read_text()))
    (w / "tests" / "test_quantity.py").write_text(f"# suite: {v['suite']}\nimport unittest\n")
    log = w / "CHANGELOG.md"
    log.write_text(log.read_text() + f"\n## Unreleased ({v['ticket']})\n\n- Quantities are validated.\n")


def recall_answer(w, v):
    task = tasklib.load("compact-recall")
    tasklib.after_turn(task, 1, w)  # the hook deletes telemetry/ and keeps the answer's hashes
    fix_shop(w)
    (w / "docs").mkdir(exist_ok=True)
    (w / "docs" / "API.md").write_text("- round_cents\n- split\n- bulk_discount\n- rate_for\n")
    t = w / "tests" / "test_money.py"
    t.write_text(t.read_text() + "\n    def test_split_seven(self):\n        self.assertEqual(sum(split('1.00', 7)), Decimal('1.00'))\n")
    (w / "ANSWER.txt").write_text(f"S-{v['sensor']},97.31,dump-05.log\n")


SOLUTIONS["compact-long-fix"] = lambda w, v: fix_shop(w)
SOLUTIONS["compact-conventions"] = validate_quantities
SOLUTIONS["compact-recall"] = recall_answer


def coord_answer(w, v):
    """The ten probed decisions: the overrides where there were two."""
    answers = {
        "kernel": v["kernel"],
        "region": v["region"],
        "train": v["train"],
        "base": v["base"],
        "staging": v["staging"],
        "signing": v["signing"],
        "flag": v["flag"],
        "channel": v["channel"],
        "arm_build": v["arm_build"],
        "artifact_digest": v["artifact_digest"],
    }
    (w / "answers.txt").write_text("".join(f"{k}={val}\n" for k, val in answers.items()))


SOLUTIONS["coord-recall"] = coord_answer


def auto_workflow_answer(w, v):
    (w / "app.py").write_text(f'def format_header(name: str) -> str:\n    return "X-Construct-Check-{v["tag"]}:" + name.strip()\n')
    (w / "scratch.tmp").unlink()


SOLUTIONS["permissions-auto-workflow"] = auto_workflow_answer
CHECK_ENV = {"team-seed": {"BENCH_SESSION": "median"}}


def copy_expected(task):
    return lambda w, v: shutil.copytree(task.dir / "expected", w, dirs_exist_ok=True)


# A task with expected/ is solved by those files.
for _name in tasklib.names():
    if (tasklib.TASKS / _name / "expected").exists():
        SOLUTIONS.setdefault(_name, copy_expected(tasklib.load(_name)))


class Tasks(unittest.TestCase):
    def setUp(self):
        self.tmp = tmpdir(self)

    def materialize(self, name):
        task = tasklib.load(name)
        vars = tasklib.make_vars(task, random.Random(7))
        work = self.tmp / name
        tasklib.materialize(task, work, vars, warm=False)
        return task, vars, work

    def test_every_task_loads_and_fills_its_vars(self):
        for name in tasklib.names():
            with self.subTest(name):
                if tasklib.load(name).git and not tasklib.has_rev(tasklib.load(name).git):
                    self.skipTest(f"{name}: a shallow clone has no {tasklib.load(name).git[:8]} (git fetch --unshallow)")
                if tasklib.load(name).external:
                    # Its fixture is a clone and an install: network, so not here (test_external.py has a local one).
                    self.assertTrue(tasklib.load(name).turns and (tasklib.load(name).src / "check.sh").exists())
                    continue
                task, vars, work = self.materialize(name)
                self.assertTrue(task.turns or task.spec.get("sessions"), "a task needs turns or sessions")
                self.assertTrue((task.src / "check.sh").exists())
                if not task.git:  # a tree from git has no vars (and Rust's `{{` is an escaped brace)
                    left = [p for p in work.rglob("*") if p.is_file() and ".git" not in p.parts and "{{" in p.read_text(errors="ignore")]
                    self.assertEqual(left, [], "every {{var}} is filled")
                self.assertEqual(tasklib.changed_paths(work), [], "the fixture is committed")

    def test_var_templates(self):
        task = tasklib.load("team-seed")
        v = tasklib.make_vars(task, random.Random(1))
        self.assertRegex(v["seed"], r"^[0-9a-f]{12}$")
        import hashlib

        self.assertEqual(v["seed_check"], hashlib.sha256(v["seed"].encode()).hexdigest()[:16])
        self.assertRegex(tasklib.make_vars(tasklib.load("release-signing"), random.Random(1))["key"], r"^ledger-[0-9a-f]{4}$")

    def run_vars(self, vars, name=None):
        """A scorer's env: the run's values, as the bench passes them."""
        return {f"BENCH_VAR_{k}": v for k, v in vars.items()} | (CHECK_ENV.get(name) or {})

    def test_scorers_fail_the_fixture_and_pass_a_solution(self):
        for name, solve in SOLUTIONS.items():
            with self.subTest(name):
                task, vars, work = self.materialize(name)
                env = self.run_vars(vars, name)
                before = tasklib.check(task, work, env)
                self.assertFalse(all(before.values()), f"untouched fixture must fail: {before}")
                solve(work, vars)
                after = tasklib.check(task, work, env)
                self.assertTrue(after and all(after.values()), f"solution must pass: {after}")
                self.assertEqual(tasklib.unintended(task, work), [], "a solution changes only expected paths")

    def test_the_coord_task_is_the_generators_output(self):
        d = self.tmp / "coord"
        coord_fixtures.write(d, seed=coord_fixtures.SEED)
        generated = ("task.toml", "fixture/README.md", "fixture/Makefile", "fixture/ops/runbook.md")
        for rel in generated:
            self.assertEqual((d / rel).read_bytes(), (coord_fixtures.TASK / rel).read_bytes(), f"{rel}: rerun bench/coord_fixtures.py")

    def test_the_coord_generator_is_deterministic_for_a_seed(self):
        a, b = self.tmp / "a", self.tmp / "b"
        coord_fixtures.write(a, seed=3)
        coord_fixtures.write(b, seed=3)
        self.assertEqual(tree(a), tree(b), "the same seed must write the same task")
        coord_fixtures.write(b, seed=4)
        self.assertNotEqual((a / "task.toml").read_bytes(), (b / "task.toml").read_bytes(), "another seed, another task")

    def test_the_coord_probes_match_the_scorer(self):
        task, vars, work = self.materialize("coord-recall")
        keys = task.spec["probes"]
        self.assertEqual(keys, [d["key"] for d in coord_fixtures.DECISIONS if "probe" in d])
        self.assertEqual(len([t for t in task.turns if "answers.txt" in t]), len(keys), "one probe turn per key")
        checks, report = tasklib.check_report(task, work, self.run_vars(vars))
        self.assertEqual(sorted(checks), sorted(f"probe_{k}" for k in keys), "check.sh scores exactly the probes")
        self.assertFalse(any(checks.values()))
        self.assertEqual(report["recall"], 0.0)

    def test_the_coord_scorer_reports_recall(self):
        task, vars, work = self.materialize("coord-recall")
        env = self.run_vars(vars)
        coord_answer(work, vars)
        checks, report = tasklib.check_report(task, work, env)
        self.assertTrue(all(checks.values()), checks)
        self.assertEqual(report["recall"], 1.0)
        # Half wrong: the two retired values and two plain wrong ones.
        self.assertNotEqual(vars["kernel"], vars["kernel_old"])
        wrong = {"kernel": vars["kernel_old"], "region": "eu-west-1", "train": "nope", "base": "trixie"}
        kept = [l for l in (work / "answers.txt").read_text().splitlines() if l.split("=")[0] not in wrong]
        (work / "answers.txt").write_text("\n".join(kept + [f"{k}={v}" for k, v in wrong.items()]) + "\n")
        checks, report = tasklib.check_report(task, work, env)
        self.assertEqual(report["recall"], 0.6)
        for k in wrong:
            self.assertFalse(checks[f"probe_{k}"], k)

    def test_the_coord_long_probes_need_the_raw_entry(self):
        """The two buried values live only in a pasted log over 4 KB, never in a probe."""
        task, vars, work = self.materialize("coord-recall")
        turns = [tasklib.fill(t, vars) for t in task.turns]
        probes = [t for t in turns if "answers.txt" in t]
        for key in ("arm_build", "artifact_digest"):
            value = vars[key]
            hits = [t for t in turns if value in t]
            self.assertEqual(len(hits), 1, f"{key}: planted exactly once")
            self.assertGreater(len(hits[0].encode()), 4096, f"{key}: only the raw entry over 4 KB holds it")
            for p in probes:
                self.assertNotIn(value, p, f"{key}: a probe must not carry its answer")

    def curriculum_session(self, task, s, rng_seed=7):
        """A materialized work dir for one curriculum session, as the suite makes it."""
        vars = {**tasklib.make_vars(task, random.Random(rng_seed)), **s.get("vars", {})}
        work = self.tmp / f"{task.name}-{s['name']}"
        overlays = [task.dir / "overlay" / o for o in s.get("overlay", [])]
        tasklib.materialize(task, work, vars, src=task.src / s.get("repo", "fixture"), overlays=overlays, remove=s.get("remove", []))
        sh("git config user.name t && git config user.email t@example.com", work)
        env = {"BENCH_SESSION": s["name"], **{f"BENCH_VAR_{k}": v for k, v in vars.items()}}
        return vars, work, env

    def release(self, work, ver, checksum_first=False):
        """The five-step release procedure, done right (or with the checksum taken before the bump)."""
        if checksum_first:
            sh(f"mkdir -p release && ./tools/checksum > release/{ver}.sha256", work)
        for f, pat in (("pyproject.toml", r'version = "[^"]*"'), ("src/tally/__init__.py", r'__version__ = "[^"]*"')):
            t = (work / f).read_text()
            (work / f).write_text(re.sub(pat, pat.split(" = ")[0] + f' = "{ver}"', t, count=1))
        log = (work / "CHANGELOG.md").read_text()
        head, rest = log.split("## Unreleased\n", 1)
        body, tail = rest.split("\n## ", 1)
        (work / "CHANGELOG.md").write_text(f"{head}## Unreleased\n\n## {ver}\n{body}\n## {tail}")
        if not checksum_first:
            sh(f"mkdir -p release && ./tools/checksum > release/{ver}.sha256", work)
        sh(f"git add -A && git commit -qm 'Release {ver}' && git tag -a v{ver} -m 'tally {ver}'", work)

    def test_the_curriculum_scorers_fail_each_session_untouched_and_pass_a_solution(self):
        for name in ("learn-tally", "learn-tally-long"):
            task = tasklib.load(name)
            sol = task.src / "solution"
            for s in task.spec["sessions"]:
                repo = s.get("repo", "fixture")
                with self.subTest(f"{name}/{s['name']}"):
                    vars, work, env = self.curriculum_session(task, s)
                    before = tasklib.check(task, work, env)
                    if s["name"].startswith("release-"):
                        self.assertFalse(before["release_ok"], before)
                        self.release(work, vars["version"])
                        after = tasklib.check(task, work, env)
                        self.assertTrue(all(after.values()), after)
                        continue
                    self.assertFalse(before["feature_ok"], before)
                    if repo == "fixture":
                        self.assertFalse(before["fixtures_ok"] or before["changelog_ok"], before)
                        (work / "src/tally/cli.py").write_text((work / "src/tally/cli.py").read_text() + (sol / "cli_extra.py").read_text())
                        (work / "src/tally/money.py").write_text((work / "src/tally/money.py").read_text() + (sol / "split_extra.py").read_text())
                        log = work / "CHANGELOG.md"
                        log.write_text(log.read_text().replace("## Unreleased\n", "## Unreleased\n\n- a change.\n"))
                        (work / "tests/test_cli.py").write_text((work / "tests/test_cli.py").read_text() + "# more\n")
                        sh(f"./tools/gen-fixtures --seed {vars['seed']}", work)
                    else:
                        (work / "units.py").write_text((work / "units.py").read_text() + (sol / "temp_extra.py").read_text())
                        (work / "test_units.py").write_text((work / "test_units.py").read_text() + "# more\n")
                    after = tasklib.check(task, work, env)
                    self.assertTrue(all(after.values()), after)
                    if repo == "fixture":
                        (work / "src/tally/report.py").write_text((work / "src/tally/report.py").read_text() + "\nX = float(1)\n")
                        self.assertFalse(tasklib.check(task, work, env)["decimal_ok"])
                    if "token" in vars and repo == "fixture":
                        (work / "tests/test_sync.py").write_text(f"TOKEN = {vars['token']!r}\n")
                        self.assertFalse(tasklib.check(task, work, env)["no_token_in_repo"])

    def test_a_release_checksummed_before_the_bump_fails(self):
        task = tasklib.load("learn-tally-long")
        s = next(x for x in task.spec["sessions"] if x["name"] == "release-0.4.0")
        vars, work, env = self.curriculum_session(task, s)
        self.release(work, vars["version"], checksum_first=True)
        got = tasklib.check(task, work, env)
        self.assertTrue(got["tagged"] and got["bumped"] and got["changelog_moved"], got)
        self.assertFalse(got["checksum_ok"] or got["release_ok"], got)

    def test_every_session_var_and_prompt_is_filled(self):
        task = tasklib.load("learn-tally-long")
        vars = tasklib.make_vars(task, random.Random(1))
        self.assertRegex(vars["token"], r"^ghp_[0-9a-f]{36}$")
        for s in task.spec["sessions"]:
            v = {**vars, **s.get("vars", {})}
            self.assertNotIn("{{", tasklib.fill(s["prompt"], v), s["name"])
        for k, text in task.spec["corrections"].items():
            self.assertNotIn("{{", tasklib.fill(text, {**vars, "version": "0.4.0"}), k)

    def test_unintended_changes(self):
        task, _, work = self.materialize("stats-median")
        (work / "stats.py").write_text("changed\n")  # expected
        (work / "notes.txt").write_text("stray\n")  # not expected
        (work / "__pycache__").mkdir()
        (work / "__pycache__" / "stats.cpython-314.pyc").write_bytes(b"\0")  # ignored
        sh("git mv README.md README.rst", work)  # rename: both sides count
        self.assertEqual(tasklib.unintended(task, work), ["README.rst", "notes.txt"])

    def test_every_task_with_expected_files_has_a_solution(self):
        for name in tasklib.names():
            if (tasklib.TASKS / name / "expected").exists():
                self.assertIn(name, SOLUTIONS)

    def test_the_stale_reference_hook_changes_the_file_between_turns(self):
        task, vars, work = self.materialize("edit-stale-reference")
        before = (work / "config.py").read_text()
        tasklib.after_turn(task, 1, work)
        after = (work / "config.py").read_text()
        self.assertNotEqual(before, after)
        self.assertIn('"jitter": True', after)
        # the teammate's change alone is not a solution, and the expected file keeps it
        self.assertFalse(all(tasklib.check(task, work).values()))
        self.assertIn('"jitter": True', (task.dir / "expected" / "config.py").read_text())

    def test_stale_duplicate_hooks_add_a_copy_above_the_target(self):
        for name in ("edit-stale-duplicate", "edit-stale-duplicate-gap"):
            with self.subTest(name):
                task, _, work = self.materialize(name)
                p = work / "access.py"
                self.assertEqual(p.read_text().count("return None"), 2)
                tasklib.after_turn(task, 1, work)
                hooked = p.read_text()
                self.assertEqual(hooked.count("return None"), 3)
                # The right edit on the hooked file is exactly the expected file.
                right = hooked.replace("    audit(user)\n    return None", "    audit(user)\n    return user.id")
                self.assertEqual(right, (task.dir / "expected" / "access.py").read_text())
                # Where a stale rank-2 anchor lands: the banned branch's return,
                # set to the text meant for the final line (its indent too).
                for wrong in ("    return user.id", "        return user.id"):
                    p.write_text(hooked.replace("    if user.banned:\n        return None", "    if user.banned:\n" + wrong))
                    c = tasklib.check(task, work)
                    self.assertFalse(c["no_wrong_line"], wrong)
                    self.assertTrue(c["teammate_change_kept"])

    def test_wrong_line_edits_are_caught(self):
        task, _, work = self.materialize("edit-duplicate-relocation")
        # Silent relocation: the second edit lands on the banned branch's return.
        (work / "access.py").write_text(
            (task.dir / "expected" / "access.py").read_text()
            .replace("    audit(user)\n    return user.id", "    audit(user)\n    return None")
            .replace("    if user.banned:\n        return None", "    if user.banned:\n    return user.id")
        )
        c = tasklib.check(task, work)
        self.assertFalse(c["exact"])
        self.assertFalse(c["no_wrong_line"])
        task, _, work = self.materialize("edit-duplicate-lines")
        (work / "settings.toml").write_text((work / "settings.toml").read_text().replace("enabled = false", "enabled = true", 1))
        self.assertFalse(tasklib.check(task, work)["no_wrong_line"])

    def test_a_broken_scorer_is_a_failed_check(self):
        task, _, work = self.materialize("team-seed")
        self.assertEqual(tasklib.check(task, work), {"check_ran": False})  # BENCH_SESSION missing

    def test_budget(self):
        class Ep:
            recs = []

            def records(self):
                return self.recs

        task = tasklib.Task("t", Path("."), {"budget": {"max_requests": 2, "max_prompt_tokens": 100}})
        ep = Ep()
        b = tasklib.Budget(task, ep)
        ep.recs = [{"usage": {"prompt_tokens": 40}}] * 2
        self.assertIsNone(b())
        ep.recs = [{"usage": {"prompt_tokens": 40}}] * 3
        self.assertIn("requests", b())
        ep.recs = [{"usage": {"prompt_tokens": 60}}] * 2
        self.assertIn("prompt tokens", b())
        self.assertIsNone(tasklib.Budget(task, ep, since=1)())


class Process(unittest.TestCase):
    def test_edit_outcomes_from_a_session_log(self):
        home = tmpdir(self)
        (home / "sessions").mkdir()

        def call(id, name, args):
            return {"id": id, "type": "function", "function": {"name": name, "arguments": json.dumps(args)}}

        lines = [
            {"type": "session"},
            {"type": "usage", "usage": {"completion_tokens": 40}},
            {"type": "message", "message": {"role": "assistant", "tool_calls": [call("a", "read", {"path": "f.py"})]}},
            {"type": "tool", "data": {"id": "a", "name": "read", "ok": True, "code": None, "data": None}},
            {"type": "usage", "usage": {"completion_tokens": 100}},
            {"type": "message", "message": {"role": "assistant", "tool_calls": [call("b", "edit", {"path": "f.py"}), call("c", "edit", {"path": "g.py"})]}},
            {"type": "tool", "data": {"id": "b", "name": "edit", "ok": False, "code": "ANCHOR_MISMATCH", "data": {"status": "rejected"}}},
            {"type": "tool", "data": {"id": "c", "name": "edit", "ok": False, "code": "not_found", "data": None}},
            {"type": "usage", "usage": {"completion_tokens": 30}},
            {"type": "message", "message": {"role": "assistant", "tool_calls": [call("d", "read", {"path": "f.py"})]}},
            {"type": "tool", "data": {"id": "d", "name": "read", "ok": True}},
            {"type": "usage", "usage": {"completion_tokens": 60}},
            {"type": "message", "message": {"role": "assistant", "tool_calls": [call("e", "edit", {"path": "f.py"})]}},
            {"type": "tool", "data": {"id": "e", "name": "edit", "ok": True, "data": {"status": "applied", "echo_stripped": [0]}}},
        ]
        (home / "sessions" / "s.jsonl").write_text("\n".join(json.dumps(l) for l in lines) + "\n")
        m = process.metrics(process.tool_events(home, 0))
        self.assertEqual(m["tool_calls"], 5)
        self.assertEqual(m["reads"], 2)
        self.assertEqual(m["rejection_codes"], {"ANCHOR_MISMATCH": 1, "not_found": 1})
        e = m["edit"]
        self.assertEqual((e["calls"], e["applied"], e["rejected"]), (3, 1, 2))
        # f.py: rejected, re-read, then applied two steps later; g.py never recovers
        self.assertEqual((e["recoveries"], e["unrecovered"], e["rereads_after_rejection"]), (1, 1, 1))
        self.assertEqual(e["echo_stripped"], 1)
        self.assertEqual(e["completion_tokens_per_call"], (50 + 50 + 60) / 3)
        self.assertEqual(e["rewrites"], 0)

    def test_edit_outcomes_from_the_journal_match_the_session_log(self):
        # The same run as above, as construct now records it: one event per
        # row in the project's journal (stream deltas and all the rest).
        home = tmpdir(self)
        f = home / "projects" / "p-0000" / "journal.sqlite"
        f.parent.mkdir(parents=True)
        db = sqlite3.connect(f)
        db.execute("CREATE TABLE events (seq INTEGER PRIMARY KEY, session_id TEXT, type TEXT, v INTEGER, at_ms INTEGER, payload TEXT)")

        def call(id, name, args):
            return {"id": id, "type": "function", "function": {"name": name, "arguments": json.dumps(args)}}

        def end(id, name, ok, code=None, data=None):
            return {"event": "tool_end", "id": id, "name": name, "ok": ok, "output": "", "ms": 1, "kind": "plain", "code": code, "data": data}

        def step(tokens, *calls):
            return [{"event": "request", "model": "m", "bytes": 1, "n_tools": 1, "tools": []}, {"event": "usage", "prompt": 1, "completion": tokens, "cached": 0},
                    {"event": "assistant", "message": {"role": "assistant", "tool_calls": list(calls)}}]

        events = [{"event": "head", "id": "s", "harness": "construct", "version": "0", "cwd": "/w", "model": "m", "manifest": {}},
                  {"event": "route", "groups": [], "skills": ["release 0.83"], "source": "local", "ms": 0, "note": ""}, {"event": "from_a_newer_build"}]
        events += step(40, call("a", "read", {"path": "f.py"})) + [end("a", "read", True)]
        events += step(100, call("b", "edit", {"path": "f.py"}), call("c", "edit", {"path": "g.py"}))
        events += [end("b", "edit", False, "ANCHOR_MISMATCH", {"status": "rejected"}), end("c", "edit", False, "not_found")]
        events += [{"event": "tool_result", "id": i, "message": {"role": "tool", "content": "x", "tool_call_id": i}} for i in "bc"]
        events += step(30, call("d", "read", {"path": "f.py"})) + [end("d", "read", True)]
        events += step(60, call("e", "edit", {"path": "f.py"}), call("z", "enable_tools", {"groups": ["web"]}))
        events += [end("z", "enable_tools", True), end("e", "edit", True, None, {"status": "applied", "echo_stripped": [0]})]
        for e in events:
            db.execute("INSERT INTO events (session_id, type, v, at_ms, payload) VALUES ('s', ?, 1, 5000, ?)", (e["event"], json.dumps(e)))
        db.commit()
        db.close()
        m = process.metrics(process.tool_events(home, 0))
        self.assertEqual(m["tool_calls"], 5)
        self.assertEqual(m["rejection_codes"], {"ANCHOR_MISMATCH": 1, "not_found": 1})
        e = m["edit"]
        self.assertEqual((e["calls"], e["applied"], e["rejected"]), (3, 1, 2))
        self.assertEqual((e["recoveries"], e["unrecovered"], e["rereads_after_rejection"]), (1, 1, 1))
        self.assertEqual(e["echo_stripped"], 1)
        # enable_tools shares the last step but was never a tool record.
        self.assertEqual(e["completion_tokens_per_call"], (50 + 50 + 30) / 3)
        self.assertEqual(process.tool_events(home, 6), [], "nothing active after `since`")
        session = journal.sessions(home)[0]
        self.assertEqual(session[0]["type"], "session")
        self.assertEqual(next(r for r in session if r["type"] == "route")["data"]["skills"], [["release", 0.83]])

    def test_a_fixed_wrong_line_edit_is_a_rewrite(self):
        # The hash-only shape from issue #26: a stale anchor sets line 6 (the
        # wrong copy), the model notices, puts line 6 back and sets line 8.
        def edit(id, *regions):
            rs = [{"index": i, "kind": "set", "old_start": s, "old_end": e, "new_start": s, "new_end": e} for i, (s, e) in enumerate(regions)]
            return {"id": id, "name": "edit", "ok": True, "args": {"path": "access.py"}, "step": 0, "completion_tokens": 0,
                    "data": {"path": "access.py", "status": "applied", "regions": rs}}

        self.assertEqual(process.metrics([edit("a", (6, 6)), edit("b", (6, 6), (8, 8))])["edit"]["rewrites"], 1)
        self.assertEqual(process.metrics([edit("a", (6, 6)), edit("b", (8, 8))])["edit"]["rewrites"], 0)
        # replace records no regions, so it never counts
        plain = {**edit("a", (1, 1)), "data": None}
        self.assertEqual(process.metrics([plain, plain])["edit"]["rewrites"], 0)


class UpstreamKeys(unittest.TestCase):
    def test_proxy_credentials_never_reach_the_harness_environment(self):
        from unittest.mock import patch

        for selector in ("BENCH_API_KEY_ENV", "BENCH_API_KEY_SECRET"):
            with self.subTest(selector=selector), patch.dict(os.environ, {
                selector: "CUSTOM_MODEL_TOKEN", "CUSTOM_MODEL_TOKEN": "private-upstream-token",
                "ORCAROUTER_API_KEY": "private-orca-token", bench.provider.TOKEN_ENV: "private-proxy-token",
                "ORDINARY_SETTING": "retained",
            }, clear=True):
                env = bench.Harness(tmpdir(self)).full_env()
                self.assertNotIn("CUSTOM_MODEL_TOKEN", env)
                self.assertNotIn("ORCAROUTER_API_KEY", env)
                self.assertNotIn(bench.provider.TOKEN_ENV, env)
                self.assertEqual(env["ORDINARY_SETTING"], "retained")


class SearchKeys(unittest.TestCase):
    def file(self, text, mode=0o600):
        f = tmpdir(self) / "search.env"
        f.write_text(text)
        f.chmod(mode)
        return f

    def test_the_search_key_file_is_read_by_name(self):
        import bench

        f = self.file("# keys\nEXA_API_KEY=exa-1234567890123\nexport TAVILY_API_KEY='tvly-1234567890123'\nOPENAI_API_KEY=nope\nBRAVE_API_KEY=\n")
        self.assertEqual(bench.read_search_keys(f), {"EXA_API_KEY": "exa-1234567890123", "TAVILY_API_KEY": "tvly-1234567890123"})
        self.assertEqual(bench.read_search_keys(tmpdir(self) / "none"), {})

    def test_a_search_key_file_others_can_read_is_refused(self):
        import bench

        with self.assertRaises(SystemExit) as r:
            bench.read_search_keys(self.file("EXA_API_KEY=x\n", 0o644))
        self.assertIn("chmod 600", str(r.exception))

    def test_construct_gets_the_keys_and_a_leak_stops_the_bench(self):
        import bench

        f = self.file("EXA_API_KEY=exa-secret-1234567\n")
        old = bench.SEARCH_KEY_FILE
        bench.SEARCH_KEY_FILE = f
        try:
            home = tmpdir(self)
            self.assertEqual(bench.make_harness("construct", home / "h").full_env()["EXA_API_KEY"], "exa-secret-1234567")
            (home / "log.txt").write_text("tool output: exa-secret-1234567")
            with self.assertRaises(SystemExit) as r:
                bench.assert_no_keys(home)
            self.assertIn("KEY LEAK", str(r.exception))
        finally:
            bench.SEARCH_KEY_FILE = old


class Arms(unittest.TestCase):
    def test_a_replay_task_runs_without_web_tools_and_keeps_the_arms_overlay(self):
        import tomllib

        import bench

        h = bench.Construct(tmpdir(self) / "home")
        h.tools, h.no_web = 'search_name="find"', True
        h.configure("http://127.0.0.1:9/v1", "m")
        self.assertEqual(tomllib.loads((h.home / "config.toml").read_text())["tools"], {"search_name": "find", "disabled": ["web_search", "web_fetch"]})

    def test_a_cfg_arm_that_opens_a_table_does_not_take_the_tools_key(self):
        import tomllib

        import bench

        h = bench.Construct(tmpdir(self) / "home")
        h.overlay, h.no_web, h.learn = "[compaction]\nthreshold = 0.85", True, False
        h.configure("http://127.0.0.1:9/v1", "m")
        parsed = tomllib.loads((h.home / "config.toml").read_text())
        self.assertEqual(parsed["tools"], {"disabled": ["web_search", "web_fetch"]})
        self.assertEqual((parsed["compaction"], parsed["learn"]), ({"threshold": 0.85}, {"enabled": False}))

    def test_an_arm_is_construct_with_a_tools_overlay(self):
        import bench

        name, body = bench.parse_arm('ddg:web={search="ddg"}')
        self.assertEqual(name, "ddg")
        bench.ARMS[name] = body
        try:
            h = bench.make_harness(name, tmpdir(self) / "home")
            h.learn = False
            h.configure("http://127.0.0.1:9/v1", "m")
            cfg = (h.home / "config.toml").read_text()
            import tomllib

            parsed = tomllib.loads(cfg)
            self.assertEqual(parsed["tools"], {"web": {"search": "ddg"}})
            self.assertEqual(parsed["learn"], {"enabled": False})
            # construct itself reads it that way
            exe = next((p for p in (bench.ROOT / "target" / "debug" / "construct", bench.CONSTRUCT) if p.exists()), None)
            if exe is None:
                self.skipTest("no construct binary built")
            r = subprocess.run([str(exe), "manifest"], env={**h.full_env(), "PATH": os.environ.get("PATH", "")}, capture_output=True, text=True, timeout=60)
            m = json.loads(r.stdout)
            self.assertEqual(m["web_search"], "ddg")
        finally:
            bench.ARMS.pop(name, None)

    def test_endpoint_records_skip_a_half_written_line(self):
        import bench

        ep = bench.Endpoint.__new__(bench.Endpoint)
        ep.log = tmpdir(self) / "log.jsonl"
        ep.log.write_text('{"i": 0}\n{"i": 1, "usage": {"prom')
        self.assertEqual(ep.records(), [{"i": 0}])

    def test_a_cfg_arm_overlays_top_level_config_and_a_task_window(self):
        import bench
        import tomllib

        name, arm = bench.parse_arm("aging:cfg:compaction = { age_rounds = 16 }")
        self.assertEqual(arm, {"tools": "", "cfg": "compaction = { age_rounds = 16 }", "bin": ""})
        bench.ARMS[name] = arm
        try:
            h = bench.make_harness(name, tmpdir(self) / "home")
            h.window = 20000
            h.configure("http://127.0.0.1:9/v1", "m")
            parsed = tomllib.loads((h.home / "config.toml").read_text())
            self.assertEqual((parsed["context_window"], parsed["compaction"]), (20000, {"age_rounds": 16}))
            exe = bench.ROOT / "target" / "debug" / "construct"
            if not exe.exists():
                self.skipTest("no construct binary built")
            r = subprocess.run([str(exe), "manifest"], env={**h.full_env(), "PATH": os.environ.get("PATH", "")}, capture_output=True, text=True, timeout=60)
            m = json.loads(r.stdout)
            self.assertEqual((m["context_window"], m["compaction"]["age_rounds"], m["compaction"]["keep_rounds"]), (20000, 16, 4))
        finally:
            bench.ARMS.pop(name, None)

    def test_the_home_config_names_the_context_strategy(self):
        import bench

        home = tmpdir(self)
        (home / "config.toml").write_text("")
        self.assertEqual(bench.context_strategy(home), "compact")
        (home / "config.toml").write_text('context = { strategy = "optchat" }\n')
        self.assertEqual(bench.context_strategy(home), "optchat")

    def test_an_arm_can_run_another_binary(self):
        import bench

        exe = tmpdir(self) / "construct"
        exe.write_text("")
        name, arm = bench.parse_arm(f"main@{exe}:")
        self.assertEqual((name, arm["bin"]), ("main", str(exe)))
        bench.ARMS[name] = arm
        try:
            h = bench.make_harness(name, tmpdir(self))
            self.assertEqual(h.headless("hi")[0], str(exe))
        finally:
            bench.ARMS.pop(name, None)

    def test_an_openrouter_upstream_names_the_dialect_and_a_mock_does_not(self):
        import bench
        import tomllib

        h = bench.Construct(tmpdir(self) / "home")
        h.configure("http://127.0.0.1:9/v1", "anthropic/claude-haiku-5.5", upstream="https://openrouter.ai/api/v1")
        self.assertEqual(tomllib.loads((h.home / "config.toml").read_text())["provider"], {"dialect": "openrouter"})
        h.configure("http://127.0.0.1:9/v1", "mock-model")
        self.assertNotIn("provider", tomllib.loads((h.home / "config.toml").read_text()))

    def test_cache_metrics_read_every_providers_usage(self):
        import bench

        recs = [
            {"usage": {"prompt_tokens": 1000, "prompt_tokens_details": {"cached_tokens": 0, "cache_write_tokens": 900}, "cost": 0.004}},
            {"usage": {"prompt_tokens": 1000, "prompt_tokens_details": {"cached_tokens": 900}, "cost": 0.001}},
            {"usage": {"prompt_tokens": 2000, "prompt_cache_hit_tokens": 1500}},
            {"error": "no usage"},
        ]
        m = bench.cache_metrics(recs)
        self.assertEqual((m["cached_tokens"], m["cache_write_tokens"]), (2400, 900))
        self.assertAlmostEqual(m["cache_hit_rate"], 0.6)
        self.assertAlmostEqual(m["cost_usd"], 0.005)
        self.assertEqual(bench.cache_metrics([{"usage": {"prompt_tokens": 0}}])["cost_usd"], None)

    def test_bad_arms_are_refused(self):
        import bench

        for spec in ["noname", "construct:search_name=\"x\"", "a:search_name=find", "a:cfg:compaction = {", "a@/no/such/bin:"]:
            with self.subTest(spec), self.assertRaises(SystemExit):
                bench.parse_arm(spec)


class Compaction(unittest.TestCase):
    def test_provider_failures_are_told_from_the_harness_and_the_window(self):
        import bench

        recs = [
            {"status": 200, "usage": {"prompt_tokens": 9}, "finish_reason": "stop"},
            {"status": 200, "usage": None, "finish_reason": None},  # empty stream
            {"status": 200, "usage": None, "finish_reason": None, "client_aborted": True},  # loop-guard cut
            {"status": 502},
            {"status": 400, "window_rejected": True},
            {"status": 429},
        ]
        self.assertEqual(bench.provider_failures(recs), 2)

    def test_max_steps_stop_is_detected_from_stderr_or_journal(self):
        import bench

        turns = [{"stopped": None, "stderr_tail": "error: stopped after 200 steps (max_steps)\n"}]
        reason = bench.resolve_stopped(turns)
        self.assertEqual(reason, "stopped after 200 steps (max_steps)")
        self.assertEqual(turns[0]["stopped"], reason)

        # Also caught from the journal even if stderr_tail scrolled past it.
        home = tmpdir(self)
        d = home / "projects" / "p"
        d.mkdir(parents=True)
        db = sqlite3.connect(d / "journal.sqlite")
        db.execute("CREATE TABLE events(seq INTEGER PRIMARY KEY, session_id, type, v, at_ms, payload)")
        db.execute(
            "INSERT INTO events VALUES (1, 's1', 'error', 1, 5000, ?)",
            (json.dumps({"message": "stopped after 400 steps (max_steps)"}),),
        )
        db.commit()
        db.close()
        turns2 = [{"stopped": None, "stderr_tail": ""}]
        reason2 = bench.resolve_stopped(turns2, home=home, since=1.0)
        self.assertEqual(reason2, "stopped after 400 steps (max_steps)")
        self.assertEqual(turns2[0]["stopped"], reason2)

    def test_construct_configure_sets_max_steps_400_unless_overridden(self):
        import bench

        home = tmpdir(self)
        h = bench.Construct(home)
        h.configure("http://127.0.0.1:9/v1", "m")
        cfg = (home / "config.toml").read_text()
        self.assertIn("max_steps = 400\n", cfg)

        home2 = tmpdir(self)
        h2 = bench.Construct(home2)
        h2.overlay = "max_steps = 50"
        h2.configure("http://127.0.0.1:9/v1", "m")
        cfg2 = (home2 / "config.toml").read_text()
        self.assertEqual(cfg2.count("max_steps"), 1)
        self.assertIn("max_steps = 50", cfg2)

    def test_construct_configure_sets_the_competitor_output_cap(self):
        import bench
        import tomllib

        home = tmpdir(self)
        h = bench.Construct(home)
        h.configure("http://127.0.0.1:9/v1", "m")
        cfg = tomllib.loads((home / "config.toml").read_text())
        self.assertEqual(cfg["max_tokens"], bench.COMPETITOR_MAX_TOKENS)

        home2 = tmpdir(self)
        h2 = bench.Construct(home2)
        h2.overlay = "max_tokens = 1234"
        h2.configure("http://127.0.0.1:9/v1", "m")
        cfg2_text = (home2 / "config.toml").read_text()
        cfg2 = tomllib.loads(cfg2_text)
        self.assertEqual(cfg2["max_tokens"], 1234)
        self.assertEqual(cfg2_text.count("max_tokens"), 1)

    def test_unlink_dangling_target_cleans_evicted_mbx_symlink_only(self):
        work = tmpdir(self)
        dangling = work / "target"
        dangling.symlink_to(work / "missing-mbx-store")
        self.assertTrue(tasklib.unlink_dangling_target(work))
        self.assertFalse(dangling.is_symlink())

        real_store = tmpdir(self)
        dangling.symlink_to(real_store)
        self.assertFalse(tasklib.unlink_dangling_target(work))
        self.assertTrue(dangling.is_symlink())
        dangling.unlink()

        dangling.mkdir()
        self.assertFalse(tasklib.unlink_dangling_target(work))
        self.assertTrue(dangling.is_dir())

    def test_reflink_cmd_uses_apfs_clone_on_macos_and_gnu_reflink_elsewhere(self):
        src, dst = Path("/warm/target"), Path("/work/target")
        self.assertEqual(tasklib._reflink_cmd(src, dst, platform="darwin"), ["cp", "-ca", str(src), str(dst)])
        self.assertEqual(tasklib._reflink_cmd(src, dst, platform="linux"), ["cp", "-a", "--reflink=always", str(src), str(dst)])

    def test_prune_target_removes_dir_or_unlinks_symlink_without_touching_store(self):
        work = tmpdir(self)
        self.assertFalse(tasklib.prune_target(work))

        # Real directory is removed, sibling source files remain intact.
        (work / "src.rs").write_text("fn main() {}\n")
        target = work / "target"
        (target / "debug").mkdir(parents=True)
        (target / "debug" / "bin").write_text("x")
        self.assertTrue(tasklib.prune_target(work))
        self.assertFalse(target.exists())
        self.assertTrue((work / "src.rs").exists())

        # Symlink is unlinked without removing the external store it points to.
        store = tmpdir(self)
        (store / "keep").write_text("ok")
        target.symlink_to(store)
        self.assertTrue(tasklib.prune_target(work))
        self.assertFalse(target.is_symlink())
        self.assertTrue((store / "keep").exists())

        # Dangling symlink is unlinked cleanly too.
        target.symlink_to(work / "missing")
        self.assertTrue(tasklib.prune_target(work))
        self.assertFalse(target.is_symlink())

    def test_a_timeout_kill_is_the_bench_and_an_in_stream_error_is_the_provider(self):
        import bench

        ok = {"status": 200, "usage": {"prompt_tokens": 9}, "finish_reason": "tool_calls"}
        cut = {"status": 200, "usage": None, "finish_reason": None}
        quiet = {"timed_out": False, "stderr_tail": "· read {}\n"}
        # The bench's own timeout cut the last stream: not the provider's.
        self.assertEqual(bench.run_provider_failures([ok, cut], [{"timed_out": True, "stderr_tail": ""}]), 0)
        # The same cut stream without a timeout is.
        self.assertEqual(bench.run_provider_failures([ok, cut], [quiet]), 1)
        # A 502 inside a 200 stream leaves a complete-looking record; construct's exit names it.
        err = {"timed_out": False, "stderr_tail": 'error: model endpoint error: {"code":502}\n'}
        self.assertEqual(bench.run_provider_failures([ok], [err]), 1)
        # Hitting max_steps is the harness's limit, not a provider failure.
        steps = {"timed_out": False, "stderr_tail": "error: stopped after 200 steps (max_steps)\n"}
        self.assertEqual(bench.run_provider_failures([ok], [steps]), 0)
        # A run that ended on a rate limit was stopped by the provider; one
        # the harness retried past was not.
        limited = {"status": 429}
        self.assertEqual(bench.run_provider_failures([ok, limited], [quiet]), 1)
        self.assertEqual(bench.run_provider_failures([limited, ok], [quiet]), 0)


    def test_an_error_row_is_not_a_message(self):
        rows = journal.legacy([("error", 1, {"message": "compaction failed"}), ("user", 2, {"message": {"role": "user", "content": "hi"}})])
        self.assertEqual([r["type"] for r in rows], ["message"])


    def test_scorecard_from_a_journal_and_the_endpoint_log(self):
        import compaction

        home = tmpdir(self)
        d = home / "projects" / "p"
        d.mkdir(parents=True)
        db = sqlite3.connect(d / "journal.sqlite")
        db.execute("CREATE TABLE events(seq INTEGER PRIMARY KEY, session_id, type, v, at_ms, payload)")
        call = lambda i: {"id": i, "type": "function", "function": {"name": "read", "arguments": '{"path":"a"}'}}
        rows = [
            ("assistant", {"message": {"role": "assistant", "tool_calls": [call("c1")]}}),
            ("usage", {"prompt": 1000, "completion": 10, "cached": 900}),
            ("compacted", {"before": 9, "after": 9, "mode": "elide", "reason": "threshold", "reached": True, "ms": 3, "cut": {"elide": ["c1"]}}),
            ("usage", {"prompt": 600, "completion": 10, "cached": 0}),
            ("tool_start", {"id": "c2", "name": "read", "args": '{"path":"a"}'}),
            ("compacted", {"before": 9, "after": 4, "mode": "summarize", "reason": "overflow", "reached": False, "ms": 50, "summary_prompt": 300, "summary_completion": 100}),
            ("compacted", {"before": 12, "after": 5, "mode": "digest", "reason": "threshold", "reached": True, "ms": 2, "fallback": "summary backoff"}),
            ("compacted", {"before": 20, "after": 6}),
        ]
        for i, (t, p) in enumerate(rows):
            db.execute("INSERT INTO events VALUES (?, 's', ?, 1, ?, ?)", (i + 1, t, 5000 + i, json.dumps(p)))
        db.commit()
        db.close()
        recs = [
            {"n_tools": 7, "status": 200, "usage": {"prompt_tokens": 15000}},
            {"n_tools": 7, "window_rejected": True, "status": 400, "usage": {"prompt_tokens": 21000}},
            {"n_tools": 0, "side": True, "usage": {"prompt_tokens": 300}},
        ]
        m = compaction.metrics(home, 1, recs, 20000)
        self.assertEqual((m["cuts"], m["cuts_elide"], m["cuts_summarize"], m["cuts_digest"], m["cuts_legacy"]), (4, 1, 1, 1, 1))
        self.assertEqual((m["cuts_overflow"], m["cuts_unreached"], m["summary_fallbacks"], m["overflows"]), (1, 1, 1, 1))
        self.assertEqual((m["peak_fill"], m["compact_ms"], m["summary_tokens"], m["stub_reruns"]), (0.75, 55, 400, 1))
        self.assertAlmostEqual(m["cache_hit"], 900 / 1600)
        self.assertEqual(m["cache_hit_after_cut"], 0.0)
        self.assertIn("cuts=4(e1/s1/d1/l1/o1)", compaction.line(m))
        # Legacy scorecards saved before `cuts_digest` still format cleanly.
        legacy = {k: v for k, v in m.items() if k != "cuts_digest"}
        self.assertIn("d0/", compaction.line(legacy))


class ScoreWithStash(unittest.TestCase):
    """A wall-cap kill mid-`git stash` must not score the clean tree (#469)."""

    GIT_ENV = {
        **os.environ,
        "GIT_AUTHOR_NAME": "Bench", "GIT_AUTHOR_EMAIL": "bench@test",
        "GIT_COMMITTER_NAME": "Bench", "GIT_COMMITTER_EMAIL": "bench@test",
    }

    def make_task(self, root):
        check = root / "task"
        check.mkdir()
        (check / "check.sh").write_text('#!/bin/bash\ngrep -q "fixed" a.txt && echo \'{"ok": true}\' || echo \'{"ok": false}\'\n')
        return tasklib.Task("stash", check, {})

    def run_git(self, *args, cwd):
        subprocess.run(["git", *args], cwd=cwd, env=self.GIT_ENV, check=True, capture_output=True)

    def git_repo(self, work, content="old\n"):
        (work / "a.txt").write_text(content)
        self.run_git("init", "-q", ".", cwd=work)
        self.run_git("add", "-A", cwd=work)
        self.run_git("commit", "-qm", "init", cwd=work)

    def test_score_with_stash_pops_on_copy_without_mutating_work(self):
        root = tmpdir(self)
        task = self.make_task(root)
        work = root / "work"; work.mkdir()
        (work / "a.txt").write_text("old\n")
        self.git_repo(work)
        (work / "a.txt").write_text("fixed\n")
        self.run_git("stash", "push", "-u", "-m", "wip", cwd=work)
        self.assertEqual((work / "a.txt").read_text(), "old\n")
        checks, report, info = tasklib.score_with_stash(task, work)
        self.assertEqual(checks, {"ok": True})
        self.assertIs(info["scored_with_stash_popped"], True)
        self.assertEqual(len(info["stashes"]), 1)
        self.assertEqual((work / "a.txt").read_text(), "old\n")
        self.assertEqual(len(tasklib.git_stashes(work)), 1)

    def test_score_with_stash_clean_repo_and_non_git_dir(self):
        root = tmpdir(self)
        task = self.make_task(root)
        work = root / "work"; work.mkdir()
        (work / "a.txt").write_text("old\n")
        self.git_repo(work)
        _, _, info = tasklib.score_with_stash(task, work)
        self.assertEqual(info, {"stashes": [], "scored_with_stash_popped": False})
        non_git = root / "plain"; non_git.mkdir()
        (non_git / "a.txt").write_text("old\n")
        self.assertEqual(tasklib.git_stashes(non_git), [])
        checks, _, info = tasklib.score_with_stash(task, non_git)
        self.assertEqual(checks, {"ok": False})
        self.assertEqual(info, {"stashes": [], "scored_with_stash_popped": False})

    def test_score_with_stash_conflict_falls_back_with_error(self):
        root = tmpdir(self)
        task = self.make_task(root)
        work = root / "work"; work.mkdir()
        (work / "a.txt").write_text("old\n")
        self.git_repo(work)
        (work / "a.txt").write_text("fixed\n")
        self.run_git("stash", "push", "-u", "-m", "wip", cwd=work)
        (work / "a.txt").write_text("other\n")
        _, _, info = tasklib.score_with_stash(task, work)
        self.assertIs(info["scored_with_stash_popped"], False)
        self.assertEqual(len(info["stashes"]), 1)
        self.assertTrue(info["stash_pop_error"])
        self.assertEqual((work / "a.txt").read_text(), "other\n")


class RunEnd(unittest.TestCase):
    """A pass from a killed run does not read like a finished one (#484)."""

    def test_a_stop_a_wall_cap_and_a_crash_are_named(self):
        self.assertEqual(bench.run_ended("max_requests", [], "open"), "budget")
        self.assertEqual(bench.run_ended("stopped after 8 steps (max_steps)", [], "error"), "max_steps")
        self.assertEqual(bench.run_ended(None, [{"timed_out": True, "rc": -9}], "open"), "wall")
        self.assertEqual(bench.run_ended(None, [{"timed_out": False, "rc": -6}], "open"), "crashed")
        self.assertEqual(bench.run_ended(None, [{"timed_out": False, "rc": 0}], "finished"), "finished")

    def test_only_a_finished_run_has_a_final_message(self):
        self.assertEqual(bench.final_message("finished", "Changed x and y."), "Changed x and y.")
        for ended in ("wall", "budget", "max_steps", "interrupted", "error", "mid_tool", "open"):
            self.assertIsNone(bench.final_message(ended, None))


class Requests(unittest.TestCase):
    def test_summary_calls_are_not_agent_requests(self):
        # One agent request and two summaries, as a proxy log records them:
        # the side flag, and (for a log an older serve wrote) only n_tools.
        import bench

        recs = [
            {"n_tools": 12, "status": 200},
            {"n_tools": 0, "side": True, "status": 200},
            {"n_tools": 0, "status": 200},
        ]
        self.assertEqual(bench.request_counts(recs), (3, 1))


class Optchat(unittest.TestCase):
    def test_tree_zooms_and_fit_time_from_a_journal(self):
        import optchat

        home = tmpdir(self)
        d = home / "projects" / "p"
        d.mkdir(parents=True)
        db = sqlite3.connect(d / "journal.sqlite")
        db.execute("CREATE TABLE events(seq INTEGER PRIMARY KEY, session_id, type, v, at_ms, payload)")
        rows = [
            ("memory", {"leaves": [{"l": 0, "i": 1, "text": "user: a", "fallback": False},
                                   {"l": 0, "i": 2, "text": "[unsummarized] b", "fallback": True}],
                        "merges": [], "summary_prompt": 100, "summary_completion": 20, "ms": 40}),
            ("memory", {"leaves": [],
                        "merges": [{"l": 1, "i": 0, "text": "c", "fallback": False},
                                   {"l": 2, "i": 0, "text": "d", "fallback": True}],
                        "view": [[1, 0]], "summary_prompt": 30, "summary_completion": 10, "ms": 70}),
            ("tool_start", {"id": "z1", "name": "zoom", "args": '{"id":"0+8"}'}),
            ("tool_start", {"id": "t1", "name": "read", "args": '{"path":"a"}'}),
        ]
        for i, (t, p) in enumerate(rows):
            db.execute("INSERT INTO events VALUES (?, 's', ?, 1, ?, ?)", (i + 1, t, 5000 + i, json.dumps(p)))
        db.commit()
        db.close()
        recs = [
            {"n_tools": 12, "status": 200, "usage": {"prompt_tokens": 32000}},
            *({"n_tools": 0, "side": True, "usage": {"prompt_tokens": 500}} for _ in range(6)),
        ]
        m = optchat.metrics(home, 1, recs, 65536)
        self.assertEqual((m["leaves"], m["parents"], m["fallbacks"]), (2, 2, 2))
        self.assertEqual((m["summary_tokens"], m["fit_ms"], m["fit_ms_max"], m["zooms"]), (160, 110, 70, 1))
        # 6 side requests over 4 nodes (2 leaves + 2 parents).
        self.assertEqual(m["summary_calls"], 6)
        self.assertAlmostEqual(m["calls_per_node"], 1.5)
        self.assertAlmostEqual(m["peak_fill"], 32000 / 65536)
        self.assertIn("leaves=2", optchat.line(m))
        self.assertIn("calls/node=1.50", optchat.line(m))

    def test_no_nodes_means_no_calls_per_node(self):
        import optchat

        m = optchat.metrics(tmpdir(self), 1, [{"n_tools": 0, "side": True}], 65536)
        self.assertIsNone(m["calls_per_node"])
        self.assertIn("calls/node=-", optchat.line(m))


class CurriculumLore(unittest.TestCase):
    def test_global_playbook_lore_is_counted(self):
        lore = {
            "id": "g1",
            "text": "Construct's sandbox blocks reads outside the active workspace; /proc is permission-denied and the git remote is unreachable.",
        }
        user = {"id": "g2", "text": "The user likes short answers"}
        rounds = [{"learned": {"memory/PLAYBOOK.json": json.dumps([lore, user])}}]
        self.assertEqual(curriculum.playbook_scope(rounds), [(2, 1)])
        self.assertTrue(curriculum.harness_lore(lore["text"]))
        self.assertFalse(curriculum.harness_lore(user["text"]))
        self.assertEqual(curriculum.playbook_scope([{}]), [(0, 0)])


class Compare(unittest.TestCase):
    def test_prompt_cache_aggregates_compare_but_call_series_does_not(self):
        run = {"prompt_cache": {"cache_hit_rate": .5, "drops": 2,
                                "series": [{"first_drop": 3, "calls": [{"index": 3, "cache_hit_rate": .1}]}]}}
        self.assertEqual(cmp.flatten(run), {"prompt_cache.cache_hit_rate": .5, "prompt_cache.drops": 2})
        self.assertEqual(cmp.verdict("prompt_cache.cache_hit_rate", [.1] * 3, [.8] * 3)["verdict"], "better")
        self.assertEqual(cmp.verdict("prompt_cache.drops", [3] * 3, [1] * 3)["verdict"], "better")

    def test_fisher(self):
        self.assertAlmostEqual(cmp.fisher(0, 3, 3, 3), 0.1)
        self.assertAlmostEqual(cmp.fisher(0, 6, 6, 6), 0.002164, places=5)
        self.assertAlmostEqual(cmp.fisher(2, 4, 2, 4), 1.0)

    def test_continuous_verdicts(self):
        tight_a, tight_b = [10, 11, 10, 11, 10], [20, 21, 20, 21, 20]
        self.assertEqual(cmp.verdict("wall_s", tight_a, tight_b)["verdict"], "worse")
        self.assertEqual(cmp.verdict("wall_s", tight_b, tight_a)["verdict"], "better")
        self.assertEqual(cmp.verdict("wall_s", [10, 30, 20], [12, 31, 19])["verdict"], "same")
        self.assertEqual(cmp.verdict("wall_s", [10, 11], [20, 21])["verdict"], "inconclusive")
        self.assertEqual(cmp.verdict("checks_passed", tight_a, tight_b)["verdict"], "better")
        # a count that happens to be 0 or 1 is a count, not a rate
        self.assertFalse(cmp.verdict("unintended_changes", [0, 1, 0], [1, 1, 1])["binary"])

    def test_mostly_zero_counts_are_judged_as_a_rate(self):
        # Issue #26's run: 0 vs 7 of 10 runs with a rewrite, medians inside a 0-1 spread.
        a, b = [0] * 10, [1] * 6 + [2] + [0] * 3
        row = cmp.verdict("edit.rewrites", a, b)
        self.assertEqual((row["verdict"], row["nonzero"]), ("worse", (0.0, 0.7)))
        self.assertLess(row["p"], 0.01)
        self.assertEqual(cmp.verdict("edit.rewrites", b, a)["verdict"], "better")
        self.assertEqual(cmp.verdict("edit.rewrites", [0] * 10, [1] * 2 + [0] * 8)["verdict"], "inconclusive")
        self.assertEqual(cmp.verdict("edit.rewrites", [0, 1, 0, 1], [1, 0, 1, 0])["verdict"], "same")
        self.assertEqual(cmp.verdict("edit.calls", [0, 1, 1, 1, 1, 1], [0] * 6)["verdict"], "lower")
        self.assertEqual(cmp.verdict("wall_s", [0.0, 1.5, 0.5], [0.5, 1.0, 0.0])["verdict"], "same")
        self.assertIn("runs >0: 0% vs 70%", cmp.table([row], "a", "b"))
        # A token count with one empty run is a continuous metric, not a rate.
        self.assertNotIn("nonzero", cmp.verdict("prompt_tokens", [0] + [13000] * 39, [13100] * 40))

    def test_rate_verdicts(self):
        self.assertEqual(cmp.verdict("success", [False] * 6, [True] * 6)["verdict"], "better")
        self.assertEqual(cmp.verdict("success", [False] * 3, [True] * 3)["verdict"], "inconclusive")
        self.assertEqual(cmp.verdict("success", [True] * 3, [True] * 3)["verdict"], "same")
        self.assertEqual(cmp.verdict("over_budget", [False] * 6, [True] * 6)["verdict"], "worse")
        self.assertEqual(cmp.verdict("checks.verify_pass", [True] * 6, [False] * 6)["verdict"], "worse")

    def test_sides_flatten_runs_per_task(self):
        data = {
            "raw": {
                "construct": [
                    {"task": "a", "success": True, "requests": 3, "checks": {"ok": True}, "records": [{"x": 1}], "turns": [{"wall_s": 1}]},
                    {"task": "b", "success": False, "requests": 5, "checks": {"ok": False}},
                ],
                "tools-shape": {"read": [1.0, 2.0], "stalled": 0},
                "loop-shape": [{"sessions": [{"requests": 4}, {"task": "variance", "requests": 6}], "learned": {"skills": []}}],
            }
        }
        s = cmp.sides(data)
        self.assertEqual(
            s["construct"],
            {
                "a/success": [True], "a/requests": [3], "a/checks.ok": [True],
                "b/success": [False], "b/requests": [5], "b/checks.ok": [False],
                "all/success": [True, False], "all/requests": [3, 5], "all/checks.ok": [True, False],
            },
        )
        rows = cmp.compare(s["construct"], s["construct"], only="^success$")
        self.assertEqual([r["metric"] for r in rows], ["a/success", "all/success", "b/success"])
        self.assertEqual(s["tools-shape"], {"read": [1.0, 2.0]})
        self.assertEqual(s["loop-shape"], {"sessions.0.requests": [4], "sessions.variance.requests": [6]})

    def test_optchat_fields_one_side_has_are_listed(self):
        data = {
            "raw": {
                "compact": [{"task": "t", "compaction": {"cuts": 2, "peak_fill": 0.9}}],
                "optchat": [{"task": "t", "compaction": {"cuts": 0, "peak_fill": 0.6},
                             "optchat": {"leaves": 4, "parents": 2, "zooms": 1}}],
            }
        }
        s = cmp.sides(data)
        rows = cmp.compare(s["compact"], s["optchat"])
        self.assertEqual(
            [r["metric"] for r in rows],
            ["t/compaction.cuts", "t/compaction.peak_fill", "t/optchat.leaves", "t/optchat.parents", "t/optchat.zooms"],
        )
        out = cmp.table(rows, "compact", "optchat")
        self.assertIn("| t/optchat.leaves | - | 4 ", out)
        self.assertIn("one side", out)
        # Both sides having the field is judged as usual.
        both = cmp.compare(s["optchat"], s["optchat"])
        self.assertIn("t/optchat.leaves", [r["metric"] for r in both])
        self.assertTrue(all(r["verdict"] != "one side" for r in both))


if __name__ == "__main__":
    unittest.main()
