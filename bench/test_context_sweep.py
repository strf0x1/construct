"""Model-free tests of the window sweep: wire compaction metrics and the report.

    python3 -m unittest bench/test_context_sweep.py
"""

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import context_sweep  # noqa: E402
import wire_compaction as wc  # noqa: E402


def rec(prompt, calls=(), *, system=1000, n=None, cached=0, side=False, rejected=False, error=None):
    r = {"n_tools": 0 if side else 4, "side": side, "system_chars": system, "n_messages": n if n is not None else prompt // 100,
         "status": 400 if (rejected or error) else 200, "prev_calls": list(calls), "t_arrive": 0, "t_end": 2000}
    if rejected:
        r["window_rejected"] = True
    if error:
        r["error"] = error
    if not (rejected or error):
        r["usage"] = {"prompt_tokens": prompt, "completion_tokens": 50, "prompt_tokens_details": {"cached_tokens": cached}}
    return r


class Wire(unittest.TestCase):
    def test_a_sharp_drop_is_a_cut_and_growth_is_not(self):
        recs = [rec(10_000), rec(20_000), rec(30_000), rec(12_000, cached=6000), rec(18_000)]
        m = wc.metrics(recs, 32_768)
        self.assertEqual(m["cuts"], 1)
        self.assertEqual(m["peak_prompt"], 30_000)
        self.assertAlmostEqual(m["cache_hit_after_cut"], 0.5)
        self.assertFalse(m["ended_on_overflow"])

    def test_small_prompts_and_other_conversations_are_not_cuts(self):
        # Under the floor, and a subagent with its own system prompt starting small.
        recs = [rec(3000), rec(1000), rec(40_000), rec(5000, system=77), rec(41_000)]
        self.assertEqual(wc.metrics(recs, None)["cuts"], 0)

    def test_overflows_and_a_run_that_ended_on_one(self):
        recs = [rec(30_000), rec(0, rejected=True), rec(20_000), rec(0, error="request exceeds the context window: prompt (33305 tokens)")]
        m = wc.metrics(recs, 32_768)
        self.assertEqual(m["overflows"], 2)
        self.assertTrue(m["ended_on_overflow"])

    def test_side_requests_are_the_cost_of_compacting(self):
        recs = [rec(30_000), rec(25_000, side=True), rec(8000)]
        m = wc.metrics(recs, 32_768)
        self.assertEqual((m["cuts"], m["side_requests"], m["side_tokens"], m["side_s"]), (1, 1, 25_050, 2.0))

    def test_a_read_repeated_after_a_cut_is_a_reread(self):
        a, b, t = "read:aaaa", "grep:bbbb", "bash:cccc"
        recs = [
            rec(10_000, [a]),
            rec(20_000, [b, t]),
            rec(21_000, [a]),          # repeat, no cut yet
            rec(21_000, [a]),          # a retry of the same request: not counted
            rec(30_000, [t]),
            rec(9000, [b]),            # the cut; this call was made before the model saw it
            rec(12_000, [a, t]),       # a again after the cut: a re-read; bash never counts
        ]
        m = wc.metrics(recs, 32_768)
        self.assertEqual((m["cuts"], m["read_repeats"], m["rereads_after_cut"]), (1, 2, 1))

    def test_rereads_are_unknown_without_prev_calls(self):
        recs = [rec(10_000), rec(20_000)]
        for r in recs:
            del r["prev_calls"]
        self.assertIsNone(wc.metrics(recs, None)["rereads_after_cut"])


def run(task, ok, prompts, wall=100.0):
    return {"task": task, "success": ok, "wall_s": wall, "checks": {"hidden_tests": ok}, "unintended_changes": 0,
            "records": [rec(p) if p else rec(0, rejected=True) for p in prompts]}


class Report(unittest.TestCase):
    def write(self, d, name, raw):
        p = Path(d) / name
        p.write_text(json.dumps({"raw": raw}))
        return str(p)

    def test_the_knee_is_the_smallest_window_near_the_control_without_overflow_endings(self):
        with tempfile.TemporaryDirectory() as d:
            ctl = self.write(d, "ctl.json", {"pi": [run("a", True, [50_000, 90_000]), run("b", True, [60_000]), run("c", False, [70_000])]})
            mid = self.write(d, "mid.json", {"pi": [run("a", True, [50_000, 20_000]), run("b", False, [60_000]), run("c", False, [70_000])]})
            # Passes one, but its runs end on overflow: not the knee.
            small = self.write(d, "small.json", {"pi": [run("a", True, [30_000, 0]), run("b", False, [30_000, 0]), run("c", False, [30_000])]})
            rep = context_sweep.report({"32768": small, "81920": mid, "245760": ctl}, control=245760)
        self.assertEqual(rep["pi"]["knee"], 81920)
        rows = rep["pi"]["rows"]
        self.assertEqual((rows[245760]["passes"], rows[81920]["passes"], rows[32768]["ended_on_overflow"]), (2, 1, 2))
        self.assertEqual(rows[81920]["cuts_median"], 0)
        self.assertEqual(rows[245760]["wall_s_per_pass"], 150.0)
        self.assertEqual(rows[81920]["by_task"], {"a": True, "b": False, "c": False})

    def test_separate_invocations_at_one_window_merge_by_harness(self):
        with tempfile.TemporaryDirectory() as d:
            one = self.write(d, "1.json", {"pi": [run("a", False, [10_000])]})
            two = self.write(d, "2.json", {"omp": [run("a", True, [10_000])]})
            rep = context_sweep.report({"65536": [one, two]})
        self.assertEqual(sorted(rep), ["omp", "pi"])
        self.assertIsNone(rep["pi"]["rows"][65536]["wall_s_per_pass"])

    def test_demand_suggests_windows_from_the_p90_peak_and_flags_a_capped_run(self):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "r.json"
            p.write_text(json.dumps({"window": 262_144, "raw": {"pi": [run("a", True, [40_000, 100_000]), run("b", True, [60_000]), run("c", False, [10_000, 0])]}}))
            x = context_sweep.demand(p)["pi"]
        self.assertEqual(x["peaks"], {"a": 100_000, "b": 60_000, "c": 10_000})
        self.assertEqual(x["p90"], 100_000)
        self.assertEqual(x["windows"], [32_768, 57_344, 81_920, 106_496])
        self.assertEqual(x["censored_runs"], 1)


if __name__ == "__main__":
    unittest.main()
