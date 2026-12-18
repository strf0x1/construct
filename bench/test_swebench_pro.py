"""The Pro adapter's config, shared spend cap and patch capture, without Harbor."""

from decimal import Decimal
from pathlib import Path
import subprocess
import tempfile
import tomllib
import unittest

import swebench_orca
import swebench_pro
import swebench_proxy
import swebench_relay


class ProTests(unittest.TestCase):
    def setUp(self):
        swebench_pro._spends.clear()

    def test_limits_default_to_a_realistic_window_inside_the_task_budget(self):
        limits = swebench_pro.limits()
        self.assertEqual((limits.context, limits.output, limits.seconds), (131_072, 8192, 2940))
        self.assertEqual(swebench_pro.limits(1200, context=65_536).context, 65_536)

    def test_config_uses_the_relay_and_lets_go_write_its_module_cache(self):
        text = swebench_pro.config("pinned", swebench_pro.limits(), '[compact]\nthreshold = 0.8\n')
        data = tomllib.loads(text)
        self.assertEqual(data["base_url"], f"http://127.0.0.1:{swebench_relay.PORT}/v1")
        self.assertEqual(data["context_window"], 131_072)
        self.assertEqual(data["sandbox"], {"mode": "workspace", "allow_write": ["/go"]})
        self.assertEqual(data["compact"]["threshold"], 0.8)

    def test_relay_readiness_probe_is_valid_python(self):
        compile(swebench_pro.RELAY_READY, "relay_ready.py", "exec")
        self.assertEqual(set(swebench_pro.staged_files("m", swebench_pro.limits(), "", "do it")),
                         {"config.toml", "instruction.md", "swebench_relay.py", "relay_ready.py"})

    @unittest.skipUnless(Path("/proc/self/fd").is_dir(), "binding through /proc needs Linux")
    def test_guard_binds_in_a_directory_past_the_socket_path_limit(self):
        with tempfile.TemporaryDirectory() as temp:
            deep = Path(temp, *["d" * 30] * 4)
            deep.mkdir(parents=True)
            spend = swebench_proxy.Spend(Decimal(0), Decimal(0))
            budget = swebench_proxy.Budget(swebench_pro.limits(), Path(temp) / "ledger", spend)
            with swebench_pro.socket_path(deep) as path, swebench_proxy.guard(path, 1, "m", budget):
                self.assertTrue((deep / swebench_pro.SOCKET).exists())
            self.assertFalse((deep / swebench_pro.SOCKET).exists())

    def test_trials_share_one_spend_cap(self):
        first = swebench_pro.spend(object(), "2", "11")
        self.assertIs(swebench_pro.spend(object(), 2, 11), first)
        self.assertEqual((first.limit, first.per_request), (Decimal(2), swebench_orca.RESERVATION))
        with self.assertRaises(ValueError):
            swebench_pro.spend(object(), "3", "11")

    def test_paid_runs_need_a_cap_that_keeps_the_wallet_reserve(self):
        for cap, wallet in ((None, "11"), ("2", None), ("7", "11"), ("0", "11")):
            with self.assertRaises(ValueError):
                swebench_pro.spend(object(), cap, wallet)
        with self.assertRaises(ValueError):
            swebench_pro.spend(None, "1", None)

    def test_capture_includes_agent_commits_and_new_files(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            repo, stage, state = root / "app", root / "stage", root / "logs"
            stage.mkdir()

            def sh(command):
                command = command.replace(swebench_pro.STAGE, str(stage)).replace(swebench_pro.STATE, str(state))
                command = command.replace("/app", str(repo))
                return subprocess.run(["sh", "-c", command], capture_output=True, text=True, check=True).stdout

            def git(*args):
                subprocess.run(["git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@t", *args],
                               check=True, capture_output=True)

            repo.mkdir()
            git("init", "-q")
            (repo / "a.txt").write_text("one\n")
            git("add", "-A")
            git("commit", "-qm", "base")
            sh(swebench_pro.base_command())
            (repo / "a.txt").write_text("two\n")
            git("commit", "-qam", "agent commit")
            (repo / "new.txt").write_text("added\n")
            size = int(sh(swebench_pro.capture_command()).split()[-1])
            patch = (state / "model.patch").read_text()
            self.assertEqual(size, len(patch.encode()))
            self.assertIn("+two", patch)
            self.assertIn("+added", patch)
            status = subprocess.run(["git", "-C", str(repo), "status", "--porcelain"], capture_output=True, text=True)
            self.assertIn("?? new.txt", status.stdout)


if __name__ == "__main__":
    unittest.main()
