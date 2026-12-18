"""Construct as a Harbor agent for SWE-bench Pro V2's locked protocol.

Harbor imports this with ``PYTHONPATH=<construct>/bench`` and
``-a harbor_construct:LockedConstruct``, plus ``--ek auto_mounting=true`` so the
agent log directory is a live bind mount. The agent phase keeps the task's
``no-network`` policy: Construct reaches the model only through the budget
guard's socket in the mounted agent log directory (see `swebench_pro`). After
the run it writes ``/logs/agent/model.patch`` for
``patch_replay:PatchReplayAgent``, which grades the diff on a pristine image.
"""

from __future__ import annotations

import json
from pathlib import Path
import subprocess
import tempfile
import uuid
from typing import Any

from harbor.agents.base import BaseAgent

import swebench
import swebench_pro


class LockedConstruct(BaseAgent):
    def __init__(self, *args: Any, construct: str, construct_dev: str, script: str | None = None,
                 upstream: str | None = None, spend_usd: Any = None, wallet_usd: Any = None,
                 timeout_sec: int = swebench_pro.TASK_SECONDS, requests: int | None = None,
                 tokens: int | None = None, context: int | None = None, output_tokens: int | None = None,
                 construct_config: str | None = None, **kwargs: Any):
        super().__init__(*args, **kwargs)
        if (script is None) == (upstream is None):
            raise ValueError("pass exactly one of script= (scripted model) or upstream= (paid)")
        self._binary = Path(construct).resolve()
        self._dev = Path(construct_dev).resolve()
        self._script = Path(script).resolve() if script else None
        self._limits = swebench_pro.limits(timeout_sec, requests=requests, tokens=tokens, context=context,
                                           output=output_tokens)
        self._extra = Path(construct_config).read_text() if construct_config else ""
        self._model = self.model_name or swebench.MODEL
        self._paid = swebench_pro.paid_provider(self._dev, upstream, self._model)
        self._spend = swebench_pro.spend(self._paid, spend_usd, wallet_usd)

    @staticmethod
    def name() -> str:
        return "construct-locked"

    def version(self) -> str:
        return subprocess.check_output([str(self._binary), "--version"], text=True).strip()

    async def setup(self, environment: Any) -> None:
        # The guard's socket must appear in the container as it is created, which takes a live bind mount.
        probe = self.logs_dir / ".construct-mount-probe"
        self.logs_dir.mkdir(parents=True, exist_ok=True)
        probe.write_text(token := uuid.uuid4().hex)
        seen = await environment.exec(command=f"cat {swebench_pro.STATE}/{probe.name}", timeout_sec=30)
        probe.unlink()
        if (seen.stdout or "").strip() != token:
            raise RuntimeError("construct-locked needs the agent log directory bind-mounted: "
                               "run Harbor with --ek auto_mounting=true")
        await environment.exec(command=f"mkdir -p {swebench_pro.STAGE}", user="root", timeout_sec=60)
        await environment.upload_file(source_path=self._binary, target_path=f"{swebench_pro.STAGE}/construct")
        await environment.exec(command=f"chmod 555 {swebench_pro.STAGE}/construct; {swebench_pro.base_command()}",
                               user="root", timeout_sec=60)

    async def run(self, instruction: str, environment: Any, context: Any) -> None:
        work = self.logs_dir.parent / "construct-host"  # Host-only: not mounted into the task container.
        exit_text = patch_bytes = None
        with tempfile.TemporaryDirectory() as stage:
            for name, text in swebench_pro.staged_files(self._model, self._limits, self._extra,
                                                        instruction).items():
                (Path(stage) / name).write_text(text)
                await environment.upload_file(source_path=Path(stage) / name,
                                              target_path=f"{swebench_pro.STAGE}/{name}")
        with swebench_pro.gateway(self._dev, work, self.logs_dir, self._model, self._limits, self._spend,
                                  self._paid, self._script) as budget:
            try:
                result = await environment.exec(command=swebench_pro.run_command(self._limits.seconds),
                                                timeout_sec=self._limits.seconds + 60)
                self.logger.info(f"construct exec rc={result.return_code}")
                exit_text = (await environment.exec(command=f"cat {swebench_pro.STATE}/construct.exit",
                                                    timeout_sec=30)).stdout
            finally:
                try:
                    captured = await environment.exec(command=swebench_pro.capture_command(), user="root",
                                                      timeout_sec=300)
                    patch_bytes = (captured.stdout or "").strip()
                    self.logger.info(f"model.patch bytes: {patch_bytes}")
                except Exception as error:  # never mask the trial outcome
                    self.logger.warning(f"patch capture failed: {error}")
                record = swebench_pro.summary(budget, self._spend, self._binary, self._extra,
                                              (exit_text or "").strip() or None, patch_bytes)
                (work / "attempt.json").write_text(json.dumps(record, indent=2) + "\n")
                context.cost_usd = float(budget.usd)
                context.metadata = {**(context.metadata or {}), "construct": record}
