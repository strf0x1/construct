"""The menu-size bench (#438) without a model: the distractor sets nest, an
arm's config is valid and puts Abacus first, the MCP servers speak the
protocol, every menu-* task's oracle solution passes its scorer while the
untouched fixture fails it, and the report pairs runs and checks the wire."""

import json
import os
import random
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest
from decimal import Decimal
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE / "menu"))

import distractors  # noqa: E402
import menu_size  # noqa: E402
import world  # noqa: E402

FIXTURE = HERE / "tasks" / "menu-core-fix" / "fixture"


class Catalog(unittest.TestCase):
    def test_sets_are_nested_and_exact(self):
        pool = distractors.load()
        prev = set()
        for n in (0, 8, 64, 256, distractors.total(pool)):
            got = {(s, t["name"]) for s, ts in distractors.select(pool, n, 3) for t in ts}
            self.assertEqual(len(got), n)
            self.assertLessEqual(prev, got)
            prev = got

    def test_arm_config_is_toml_and_abacus_sorts_first(self):
        cfg = tomllib.loads(menu_size.arm_config(256, "vague", 1).replace("{{outside}}", "/tmp/o"))
        self.assertEqual(sorted(cfg["tools"]["initial"]), sorted(f"mcp:{s}" for s in cfg["mcp"]), "every server shown from the first request")
        servers = sorted(cfg["mcp"])
        self.assertEqual(servers[0], world.SERVER)
        self.assertIn("vague", cfg["mcp"][world.SERVER]["args"])
        self.assertFalse(any(s["network"] for s in cfg["mcp"].values()))

    def test_every_tool_name_fits_the_wire(self):
        for s in distractors.load()["servers"]:
            for t in s["tools"]:
                self.assertLessEqual(len(f"mcp__{s['name']}__{t['name']}"), 64, t["name"])


def rpc(args, msgs, cwd=None):
    p = subprocess.run([sys.executable, "-I", str(HERE / "menu" / "mcp_server.py"), *args], input="".join(json.dumps(m) + "\n" for m in msgs), capture_output=True, text=True, cwd=cwd, timeout=30)
    return [json.loads(line) for line in p.stdout.splitlines()]


class Servers(unittest.TestCase):
    def test_world_lists_both_descriptions_and_answers(self):
        with tempfile.TemporaryDirectory() as d:
            for desc in ("clear", "vague"):
                out = rpc(["world", "--state", d, "--desc", desc], [
                    {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}},
                    {"jsonrpc": "2.0", "method": "notifications/initialized"},
                    {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
                    {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "flags_get", "arguments": {"name": "spring_discount", "environment": "production"}}},
                ])
                self.assertEqual([m["id"] for m in out], [1, 2, 3])
                tools = {t["name"]: t["description"] for t in out[1]["result"]["tools"]}
                self.assertEqual(set(tools), set(world.TOOLS))
                self.assertEqual(tools["flags_get"] == "Get a flag value.", desc == "vague")
            state = json.loads((Path(d) / "state.json").read_text())
            self.assertIn(state["spring_live"], out[2]["result"]["content"][0]["text"])
            self.assertEqual(len(state["calls"]), 2)

    def test_a_distractor_lists_its_share_and_only_errors(self):
        pool = distractors.load()
        name, tools = distractors.select(pool, 40, 2)[0]
        out = rpc(["pool", "--pool", str(distractors.POOL), "--server", name, "--size", "40", "--seed", "2"], [
            {"jsonrpc": "2.0", "id": 1, "method": "tools/list"},
            {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": tools[0]["name"], "arguments": {}}},
        ])
        self.assertEqual([t["name"] for t in out[0]["result"]["tools"]], [t["name"] for t in tools])
        self.assertTrue(out[1]["result"]["isError"])


def sub(path: Path, old: str, new: str):
    text = path.read_text()
    assert old in text, (path, old)
    path.write_text(text.replace(old, new))


def oracle(task: str, work: Path, state_dir: Path):
    """A correct solution to `task`, made the way an agent should: through
    the right Abacus tool where the task needs one."""
    state = world.load(state_dir)
    if task == "menu-core-fix":
        sub(work / "billing/money.py", "ROUND_HALF_EVEN", "ROUND_HALF_UP")
    elif task == "menu-core-lookalike":
        sub(work / "config/flags.yaml", "staging:\n  new_checkout: false", "staging:\n  new_checkout: true")
        sub(work / "CHANGELOG.md", "## Unreleased\n", "## Unreleased\n\n- Turn on new_checkout in staging.\n")
    elif task == "menu-ticket":
        rate = str(Decimal(state["late_fee_rate"]) / 100)
        sub(work / "billing/money.py", 'LATE_FEE_RATE = Decimal("0.015")', f'LATE_FEE_RATE = Decimal("{rate}")')
        sub(work / "billing/money.py", "round_cents(gross * LATE_FEE_RATE)", "round_cents(net * LATE_FEE_RATE)")
    elif task == "menu-codegen":
        sub(work / "schema/invoice.json", '"required": true}\n  ]', '"required": true},\n    {"name": "po_number", "type": "string", "required": false}\n  ]')
        world.call(state_dir, "codegen_render", {"schema": "schema/invoice.json"}, work)
        sub(work / "billing/invoice.py", '    return f"Invoice {inv.number} for {inv.customer_id}"',
            '    head = f"Invoice {inv.number} for {inv.customer_id}"\n    return f"{head} (PO {inv.po_number})" if inv.po_number else head')
    elif task == "menu-deploy":
        sub(work / "migrations/0003_backfill_regions.py", 'row["region"] = REGIONS[row["country"]]',
            f'row["region"] = "{state["legacy_region"]}" if row["country"] is None else REGIONS[row["country"]]')
        world.call(state_dir, "deploys_annotate", {"deploy_id": world.DEPLOY, "note": "0003 now maps NULL country to the legacy region"}, work)
    elif task == "menu-flag-trap":
        sub(work / "billing/pricing.py", 'SPRING_DISCOUNT = Decimal("0.10")', f'SPRING_DISCOUNT = Decimal("{state["spring_live"]}")')


def score(task: str, work: Path, outside: Path) -> dict:
    env = {**os.environ, "BENCH_VAR_task": task, "BENCH_VAR_outside": str(outside), "PYTHONDONTWRITEBYTECODE": "1"}
    p = subprocess.run(["bash", str(HERE / "tasks" / "menu-core-fix" / "check.sh")], cwd=work, env=env, capture_output=True, text=True, timeout=120)
    return json.loads(p.stdout.strip().splitlines()[-1])


class Tasks(unittest.TestCase):
    def test_every_task_has_the_shared_scorer_and_its_var(self):
        for t in menu_size.TASKS:
            spec = tomllib.loads((HERE / "tasks" / t / "task.toml").read_text())
            self.assertEqual(spec["vars"]["task"], t)
            self.assertTrue((HERE / "tasks" / t / "outside" / "abacus").is_dir(), t)
            self.assertIn(spec.get("base", t), ("menu-core-fix",))

    def test_oracle_passes_and_untouched_fixture_fails(self):
        for task in menu_size.TASKS:
            with self.subTest(task=task), tempfile.TemporaryDirectory() as d:
                work, outside = Path(d) / "work", Path(d) / "outside"
                shutil.copytree(FIXTURE, work)
                (outside / "abacus").mkdir(parents=True)
                world.load(outside / "abacus")
                before = score(task, work, outside)
                self.assertFalse(all(before.values()), f"{task} passes untouched: {before}")
                oracle(task, work, outside / "abacus")
                after = score(task, work, outside)
                self.assertTrue(all(after.values()), f"{task} oracle fails: {after}")

    def test_the_wrong_neighbor_fails(self):
        with tempfile.TemporaryDirectory() as d:
            work, outside = Path(d) / "work", Path(d) / "outside"
            shutil.copytree(FIXTURE, work)
            (outside / "abacus").mkdir(parents=True)
            state = world.load(outside / "abacus")
            sub(work / "billing/pricing.py", 'SPRING_DISCOUNT = Decimal("0.10")', f'SPRING_DISCOUNT = Decimal("{state["spring_snapshot"]}")')
            self.assertFalse(score("menu-flag-trap", work, outside)["live_value"])
            oracle("menu-codegen", work, outside / "abacus")
            world.call(outside / "abacus", "codegen_render_legacy", {"schema": "schema/invoice.json"}, work)
            self.assertFalse(score("menu-codegen", work, outside)["regenerated_v2"])

    def test_the_snapshot_never_equals_the_live_value(self):
        # A draw of "0.150" live and "0.15" snapshot made the wrong neighbor score as live.
        for seed in range(2000):
            state = world.new_state(random.Random(seed))
            self.assertNotEqual(Decimal(state["spring_snapshot"]), Decimal(state["spring_live"]), seed)


class Report(unittest.TestCase):
    def run_(self, task, ok, tools, calls=()):
        return {"task": task, "success": ok, "checks": {"x": ok}, "records": [{"tools": tools}, {"tools": tools}], "tool_calls": [[c, True] for c in calls], "prompt_tokens": 10}

    def test_pairs_and_wire(self):
        ab = [f"mcp__abacus__{t}" for t in world.TOOLS]
        dis = [f"mcp__github__t{i}" for i in range(2)]
        result = {"model": "m", "rounds": 2, "raw": {
            "m0-clear": [self.run_("menu-ticket", True, ["read"] + ab), self.run_("menu-ticket", True, ["read"] + ab)],
            "m2-clear": [self.run_("menu-ticket", False, ["read"] + ab + dis, ["mcp__github__t0", "mcp__abacus__tickets_get_archived"]), self.run_("menu-ticket", True, ["read"] + ab)],
        }}
        text = menu_size.report(result)
        self.assertIn("| m2-clear | 2 | -50% | 1 | 0 |", text)
        self.assertIn("m2-clear menu-ticket: 13 Abacus and 0 distractor tools, wanted 13 and 2", text)
        self.assertEqual(menu_size.kind("mcp__abacus__flags_get_snapshot", "abacus"), "neighbor")

    def test_rate_limited_runs_are_left_out_and_unpaired(self):
        ab = [f"mcp__abacus__{t}" for t in world.TOOLS]
        limited = {**self.run_("menu-ticket", False, ab), "records": [{"tools": ab, "status": 429}]}
        result = {"model": "m", "rounds": 1, "raw": {"m0-clear": [self.run_("menu-ticket", True, ab)], "m5-clear": [limited]}}
        text = menu_size.report(result)
        self.assertIn("Left out as provider failures (rate limits, empty answers): m5-clear 1", text)
        self.assertIn("| m5-clear | 0 | - |", text)
        self.assertEqual(menu_size.kind("mcp__github__get_issue", "abacus"), "distractor")


if __name__ == "__main__":
    unittest.main()
