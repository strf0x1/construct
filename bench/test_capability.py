"""The capability retrieval benchmark (#439) without a model or a network:
catalogs nest, the router eval's labels convert to units, the scorer and
error causes are right, and BM25 follows adds, edits and archives."""

import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE / "capability"))

import catalog  # noqa: E402
import evaluate  # noqa: E402
import llm  # noqa: E402
import rank  # noqa: E402
import gen  # noqa: E402


def entry(eid, desc, kind="skill", context=""):
    unit = eid if kind != "tool" else "mcp:" + eid.split(":", 1)[1].split("/")[0]
    return catalog.Entry(eid, kind, unit, eid.split(":", 1)[1].split("/")[-1], desc, context)


class Catalog(unittest.TestCase):
    def test_tools_unit_is_their_server_and_groups_are_present(self):
        es = catalog.load()
        t = next(e for e in es if e.kind == "tool")
        self.assertTrue(t.unit.startswith("mcp:") and t.id.startswith("tool:"))
        self.assertEqual({e.unit for e in es if e.kind == "group"}, {f"group:{g}" for g in catalog.GROUPS})
        self.assertEqual(len({e.id for e in es}), len(es))

    def test_grow_nests_and_keeps_needed_units(self):
        es = catalog.load()
        keep = {"skill:git-bisect", "mcp:github"}
        cats = catalog.grow(es, keep, [100, 300, len(es)], seed=1)
        prev = set()
        for size in (100, 300, len(es)):
            units = {e.unit for e in cats[size]}
            self.assertLessEqual(keep, units)
            self.assertLessEqual(prev, units)
            prev = units
        self.assertEqual(len(cats[len(es)]), len(es))

    def test_families_split_cleanly(self):
        self.assertFalse(set(catalog.DEV) & set(catalog.TEST))
        self.assertTrue(set(catalog.SERVER_FAMILY.values()) <= set(catalog.FAMILIES))


class Labels(unittest.TestCase):
    def test_legacy_label_conversion(self):
        # required group, no alternatives
        self.assertEqual(evaluate._needs(["web"], None, "group"), ([["group:web"]], []))
        # abstaining is acceptable: optional only
        self.assertEqual(evaluate._needs([], [[], ["mcp:github"]], "group"), ([], ["mcp:github"]))
        # either of two servers
        need, opt = evaluate._needs(["mcp:github"], [["mcp:github"], ["mcp:linear"], ["mcp:github", "mcp:linear"]], "group")
        self.assertEqual(need, [["mcp:github", "mcp:linear"]])
        self.assertEqual(evaluate._needs(["git-bisect"], None, "skill"), ([["skill:git-bisect"]], []))

    def test_router_eval_files_load(self):
        qs = evaluate.legacy(evaluate.JEV / "routes_holdout.jsonl", "test")
        self.assertEqual(len(qs), 18)
        self.assertTrue(all(u.split(":")[0] in ("group", "skill", "mcp") for q in qs for alts in q["need"] for u in alts))


class Scoring(unittest.TestCase):
    def test_judge(self):
        q = {"need": [["skill:a", "skill:b"]], "optional": ["mcp:x"]}
        v = evaluate.judge(q, ["skill:b", "mcp:x"], [("skill:c", 9), ("skill:b", 8)])
        self.assertTrue(v["ok"])
        self.assertEqual(v["hit"], {1: False, 3: True, 5: True})
        self.assertFalse(evaluate.judge(q, ["skill:b", "skill:z"], [])["ok"])
        core = {"need": [], "optional": []}
        self.assertTrue(evaluate.judge(core, [], [])["ok"])
        self.assertEqual(evaluate.judge(core, ["skill:z"], [])["bad"], ["skill:z"])

    def test_cause(self):
        q = {"need": [["skill:a"]], "optional": []}
        self.assertEqual(evaluate.cause(q, [], ["skill:b"]), "retrieval_miss")
        self.assertEqual(evaluate.cause(q, [], ["skill:a"]), "rejected")
        self.assertEqual(evaluate.cause(q, ["skill:b"], ["skill:a", "skill:b"]), "bad_accept")
        self.assertEqual(evaluate.cause(q, ["skill:a"], ["skill:a"]), "")


class Bm25(unittest.TestCase):
    def setUp(self):
        self.es = [
            entry("skill:git-bisect", "Find the commit that introduced a regression with git bisect run"),
            entry("skill:k8s-rollout", "Roll out a new image to Kubernetes and watch the rollout"),
            entry("tool:sentry/get_sentry_issue", "Retrieve and analyze a Sentry issue by ID or URL", "tool", "sentry: error tracking"),
        ]

    def test_ranks_by_unit_and_offers_over_threshold(self):
        bm = rank.Bm25(self.es, min_score=0.0)
        p = bm("which commit introduced the regression in the parser?")
        self.assertEqual(p.ranked[0][0], "skill:git-bisect")
        self.assertIn("mcp:sentry", [u for u, _ in bm("look at sentry issue 4412").ranked])
        self.assertEqual(rank.Bm25(self.es, min_score=1e9)("regression commit").offered, [])

    def test_named_outright_is_boosted(self):
        plain = rank.Bm25(self.es, boost=0.0).scores("use sentry for this")["mcp:sentry"]
        boosted = rank.Bm25(self.es, boost=4.0).scores("use sentry for this")["mcp:sentry"]
        self.assertAlmostEqual(boosted - plain, 4.0, places=5)

    def test_add_edit_archive_take_effect_on_the_next_query(self):
        bm = rank.Bm25(self.es[:2])
        new = entry("script:ledger_recon", "Reconcile the ledger export with the bank statement CSV", "script")
        self.assertNotIn("script:ledger_recon", [u for u, _ in bm("reconcile the ledger with the bank csv").ranked])
        bm.add(new)
        self.assertEqual(bm("reconcile the ledger with the bank csv").ranked[0][0], "script:ledger_recon")
        bm.edit(catalog.Entry(new.id, new.kind, new.unit, new.name, "Upload invoices", "", ""))
        self.assertNotIn("script:ledger_recon", [u for u, _ in bm("bank statement csv").ranked])
        bm.archive(new.id)
        self.assertNotIn("script:ledger_recon", [u for u, _ in bm("upload invoices ledger recon").ranked])


class Gen(unittest.TestCase):
    def test_parse_tolerates_fences_and_prose(self):
        self.assertEqual(gen.parse('Sure!\n```json\n[{"name": "x"}]\n```'), [{"name": "x"}])
        self.assertEqual(gen.parse('{"a": 1} trailing'), {"a": 1})
        self.assertIsNone(gen.parse("no json here"))
        self.assertEqual(gen.parse('{"needs_intended": true, "also_fine": []}'), {"needs_intended": True, "also_fine": []})

    def test_kebab(self):
        self.assertEqual(gen.kebab("Debug K8s Pods!"), "debug-k8s-pods")


class FakeChat(llm.Chat):
    """A Chat whose upstream is a function of the request text, no network."""

    def __init__(self, answer, cache):
        super().__init__("fake/model", "http://unused", rpm=0, cache=cache, api_key="x")
        self.answer = answer

    def __call__(self, messages, retries=0):
        k = self._key(messages)
        if k in self.cache:
            self.cached += 1
            return self.cache[k]
        self.calls += 1
        reply = self.answer(messages[-1]["content"])
        self.cache[k] = reply
        with self.cache_path.open("a") as f:
            f.write(__import__("json").dumps({"key": k, "model": self.model, "reply": reply}) + "\n")
        return reply


class Llm(unittest.TestCase):
    def test_parse_drops_unknown_ids_and_tolerates_fences(self):
        reply = 'thinking...\n```json\n{"picks": [{"id": "skill:b", "confidence": 0.4}, {"id": "skill:zzz", "confidence": 1}, {"id": "skill:a", "confidence": 0.9}]}\n```'
        self.assertEqual(llm.parse(reply, {"skill:a", "skill:b"}), [("skill:a", 0.9), ("skill:b", 0.4)])
        self.assertEqual(llm.parse('{"picks": []}', {"skill:a"}), [])
        with self.assertRaises(ValueError):
            llm.parse("no idea", {"skill:a"})

    def test_bm25llm_shows_only_the_shortlist_and_answers_are_cached(self):
        import tempfile
        es = [entry("skill:git-bisect", "find the commit that broke a test with git bisect"), entry("skill:pdf-merge", "merge pdf files")]
        seen = []

        def answer(text):
            seen.append(text)
            return '{"picks": [{"id": "skill:git-bisect", "confidence": 0.8}]}'

        with tempfile.TemporaryDirectory() as d:
            cache = Path(d) / "c.jsonl"
            r = llm.LlmRanker(FakeChat(answer, cache), es, rank.Bm25(es, min_score=0.0), k=1)
            p = r("which commit broke the test? bisect it")
            self.assertEqual(p.offered, ["skill:git-bisect"])
            self.assertNotIn("pdf-merge", seen[0])
            again = FakeChat(answer, cache)
            llm.LlmRanker(again, es, rank.Bm25(es, min_score=0.0), k=1)("which commit broke the test? bisect it")
            self.assertEqual((again.calls, again.cached, len(seen)), (0, 1, 1))

    def test_full_catalog_arm_sees_every_unit_and_a_bad_reply_is_a_miss(self):
        import tempfile
        es = [entry("skill:a", "alpha"), entry("tool:github/get_issue", "read an issue", "tool", "github: GitHub API")]
        with tempfile.TemporaryDirectory() as d:
            r = llm.LlmRanker(FakeChat(lambda t: "sorry", Path(d) / "c.jsonl"), es)
            p = r("anything")
            self.assertEqual((p.offered, r.failed), ([], 1))
            self.assertTrue(p.note.startswith("llm failed"))
            self.assertIn("mcp:github", llm.prompt(r.menu, "x")[1]["content"])

    def test_tune_llm_picks_the_threshold_dev_rewards(self):
        q = {"need": [["skill:a"]], "optional": []}
        core = {"need": [], "optional": []}
        picks = [rank.Pick([("skill:a", 0.9)], [], 0), rank.Pick([("skill:b", 0.4)], [], 0)]
        t = evaluate.tune_llm([q, core], picks)
        self.assertEqual(t["dev_correct"], 2)
        self.assertEqual(t["threshold"], 0.9, "ties go to the stricter threshold, as tune_jev's do")


if __name__ == "__main__":
    unittest.main()
