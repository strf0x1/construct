"""Run Construct on SWE-bench Pro V2 tasks under Harbor's locked protocol.

Harbor owns the task container, its offline agent phase and the verifier; this
module owns everything Construct-specific, so `harbor_construct.py` stays a thin
adapter and the logic here is testable without Harbor. The model route is the
Verified runner's: a per-trial recording proxy and budget guard on the host,
whose Unix socket sits in the trial's agent log directory (Harbor bind-mounts
it at /logs/agent), and `swebench_relay.py` bridging the container's loopback to
it. The agent phase therefore needs no network at all. One spend cap covers
every trial in the Harbor process.
"""

import contextlib
import dataclasses
from decimal import Decimal
import os
from pathlib import Path
import threading

import swebench
import swebench_orca
import swebench_proxy
import swebench_relay
import swebench_run

# Locked protocol: 50 minutes per task. Leave a minute to export the patch.
TASK_SECONDS = 3000
LIMITS = {"requests": 150, "tokens": 6_000_000, "context": 131_072, "output": 8192}
WALLET_RESERVE = Decimal("5")
# Go images keep GOPATH (and its module cache) at /go, outside $HOME.
SANDBOX_WRITE = ("/go",)
STAGE = "/opt/construct-bench"
STATE = "/logs/agent"
SOCKET = "model.sock"
REPO = ("repo=$(git -C /app rev-parse --show-toplevel 2>/dev/null"
        " || git -C /testbed rev-parse --show-toplevel 2>/dev/null || echo /app)")
# Wait for the relay, as swebench_container.sh does, before Construct's first request.
RELAY_READY = (f"import socket, time\nfor _ in range(100):\n    try:\n"
               f"        socket.create_connection(('127.0.0.1', {swebench_relay.PORT}), timeout=.1).close(); break\n"
               f"    except OSError:\n        time.sleep(.05)\nelse:\n    raise SystemExit('model relay did not start')\n")

_spends = {}
_spends_lock = threading.Lock()


def limits(timeout_sec=TASK_SECONDS, **overrides):
    values = LIMITS | {k: v for k, v in overrides.items() if v is not None}
    return swebench_proxy.Limits(int(values["requests"]), int(values["tokens"]), int(timeout_sec) - 60,
                                 int(values["context"]), int(values["output"]))


def spend(paid, spend_usd, wallet_usd):
    """One Spend per cap for the whole Harbor process, so concurrent trials share it."""
    if not paid:
        if spend_usd is not None or wallet_usd is not None:
            raise ValueError("spend_usd and wallet_usd apply to paid runs only")
        key = ("scripted",)
        make = lambda: swebench_proxy.Spend(Decimal(0), Decimal(0))  # noqa: E731
    else:
        if spend_usd is None or wallet_usd is None:
            raise ValueError("a paid run needs spend_usd and a confirmed wallet_usd")
        cap, wallet = Decimal(str(spend_usd)), Decimal(str(wallet_usd))
        if not Decimal(0) < cap or wallet - cap < WALLET_RESERVE:
            raise ValueError(f"spend_usd must be positive and leave ${WALLET_RESERVE} of wallet_usd unspent")
        key = ("paid", cap, wallet)
        make = lambda: swebench_proxy.Spend(cap, swebench_orca.RESERVATION)  # noqa: E731
    with _spends_lock:
        if any(k[0] == key[0] and k != key for k in _spends):
            raise ValueError("every trial in one Harbor job must use the same spend cap")
        return _spends.setdefault(key, make())


def config(model, limits, extra=""):
    text = swebench_run.config(model, limits, extra)
    allow = "[" + ", ".join(f'"{path}"' for path in SANDBOX_WRITE) + "]"
    return text.replace('[sandbox]\nmode = "workspace"\n', f'[sandbox]\nmode = "workspace"\nallow_write = {allow}\n', 1)


def base_command():
    return f"{REPO}; git -C \"$repo\" rev-parse HEAD > {STAGE}/base"


def run_command(seconds):
    """Start the relay, then run Construct from the task repository with its home under the agent logs."""
    return "\n".join([
        "set -u", REPO, 'cd "$repo"',
        "py=$(command -v python3) || { echo 'no python3 for the model relay' >&2; echo 127 > "
        f"{STATE}/construct.exit; exit 127; }}",
        f'"$py" -I {STAGE}/swebench_relay.py {STATE}/{SOCKET} &', "relay=$!",
        "trap 'kill \"$relay\" 2>/dev/null' EXIT",
        f"\"$py\" -I -c \"$(cat {STAGE}/relay_ready.py)\"",
        # Landlock grants only paths that exist: make the caches the sandbox allows under $HOME.
        'home=${HOME:-/root}; mkdir -p "$home/.cache" "$home/.npm" "$home/go/pkg" 2>/dev/null',
        f"export CONSTRUCT_HOME={STATE}/construct-home OPENAI_API_KEY=via-proxy",
        'mkdir -p "$CONSTRUCT_HOME"', f'cp {STAGE}/config.toml "$CONSTRUCT_HOME/config.toml"',
        f"timeout -k 30 {int(seconds)} {STAGE}/construct run --json -- \"$(cat {STAGE}/instruction.md)\""
        f" > {STATE}/construct.jsonl 2> {STATE}/construct.stderr",
        f"echo $? > {STATE}/construct.exit",
    ])


def capture_command():
    """Diff from the recorded base, so the agent's own commits and new files are included."""
    return (f"pkill -INT -f '[/]{STAGE[1:]}/construct run' >/dev/null 2>&1; sleep 3; "
            f"mkdir -p {STATE}; {REPO}; cd \"$repo\" && git add -A 2>/dev/null; "
            f"git diff --cached --binary \"$(cat {STAGE}/base)\" > {STATE}/model.patch 2>/dev/null; "
            f"git reset -q 2>/dev/null; wc -c < {STATE}/model.patch; true")


def staged_files(model, limits, extra, instruction):
    """What `setup` and `run` copy into STAGE, besides the Construct binary."""
    return {"config.toml": config(model, limits, extra), "instruction.md": instruction,
            "swebench_relay.py": Path(swebench_relay.__file__).read_text(), "relay_ready.py": RELAY_READY}


def paid_provider(dev, upstream, model):
    return swebench_orca.Orca(dev, upstream, model) if upstream else None


@contextlib.contextmanager
def socket_path(directory):
    """A path to `directory/SOCKET` short enough to bind: Harbor's job paths pass the 108-byte limit."""
    path = Path(directory) / SOCKET
    if len(str(path)) < 100:
        yield path
        return
    fd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY)
    try:
        yield Path(f"/proc/self/fd/{fd}/{SOCKET}")
    finally:
        os.close(fd)


@contextlib.contextmanager
def gateway(dev, work, sockets, model, limits, spend, paid, script):
    """Serve this trial's budget guard on `sockets/SOCKET`, behind its own recording proxy."""
    work.mkdir(parents=True, exist_ok=True)
    budget = swebench_proxy.Budget(limits, work / "budget.jsonl", spend)
    with (socket_path(sockets) as path,
          swebench_run.recording_proxy(dev, script, work, paid) as upstream,
          swebench_proxy.guard(path, upstream, model, budget, provider=paid, session_id=work.parent.name)):
        yield budget


def summary(budget, spend, binary, construct_config, exit_text, patch_bytes):
    return {"limits": dataclasses.asdict(budget.limits), "budget_stop": budget.stop, "requests": budget.requests,
            "tokens": budget.tokens, "usd": str(budget.usd), "run": spend.snapshot(),
            "construct_sha256": swebench.sha256(binary), "construct_config": construct_config,
            "construct_exit": exit_text, "patch_bytes": patch_bytes}
