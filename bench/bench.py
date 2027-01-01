#!/usr/bin/env -S python3 -u
"""Benchmark construct against Hermes Agent and opencode.

Every harness gets its own fresh home, its own recording endpoint
(`construct-dev serve`), a warm-up run, and then interleaved rounds. All
model traffic goes through that endpoint, so timings and token counts are
measured the same way, outside the harnesses. pi and Oh My Pi (`--harness pi
omp`) run only when named; like hermes and opencode they run under bwrap.

  bench.py size
  bench.py frame     [--rounds N]                 first frame / ready, in a pty
  bench.py tools     [--rounds N] [--calls N]     tool-call latency (scripted model)
  bench.py memory    [--rounds N] [--steps N]     RSS over a long task (scripted model)
  bench.py task      [--rounds N] --model M [--tasks NAME ...]   real tasks (bench/tasks/) via OpenRouter
                     [--script STEPS.json]        ... or a scripted model, to dry-run a task's plumbing
  bench.py discovery [--rounds N] --model M       finding the right skill in the index (release-signing)
  bench.py loop      [--rounds N] --model M       the learning loop on the team-seed task
  bench.py curriculum [--rounds N] --model M --arm ...   six sessions in one home (learn-tally): what learning saves
  bench.py compare   A.json [B.json] [--a SIDE --b SIDE]   verdict per metric; exit 1 on any `worse`
  bench.py note      "text" [RESULT.json ...]     append a dated entry to results/logs/observations.local.md

Results land in bench/results/<suite>-<timestamp>.json, each with a manifest
of what produced it. Tasks are directories: see bench/tasklib.py.
"""

import argparse
import hashlib
import json
import os
import platform
import random
import re
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
from pathlib import Path

import compaction
import compare as cmp
import journal
import optchat
import process
import provider
import tasklib
import wire_compaction
import triage

ROOT = Path(__file__).resolve().parent.parent
RESULTS = ROOT / "bench" / "results"
# Overridable like BENCH_CONSTRUCT: a long bench can run from a copy that a
# target-cache GC cannot evict mid-run.
DEV = Path(os.environ.get("BENCH_DEV", ROOT / "target" / "debug" / "construct-dev"))
CONSTRUCT = Path(os.environ.get("BENCH_CONSTRUCT", ROOT / "target" / "release" / "construct"))
def resolve_bin(name: str, env_var: str):
    """Find a competitor binary without pinning a version or a machine: an
    explicit override first, then $PATH (mise/pipx put a shim there), then
    `mise which`. Returns None if it isn't installed — preflight() reports that
    with an install hint rather than failing deep inside a run."""
    override = os.environ.get(env_var)
    if override:
        return Path(override)
    found = shutil.which(name)
    if found:
        return Path(found)
    try:
        r = subprocess.run(["mise", "which", name], capture_output=True, text=True, timeout=10)
        if r.returncode == 0 and r.stdout.strip():
            return Path(r.stdout.strip())
    except Exception:
        pass
    return None


# Resolved lazily-ish at import; may be None when the tool isn't installed.
HERMES = resolve_bin("hermes", "BENCH_HERMES")
OPENCODE = resolve_bin("opencode", "BENCH_OPENCODE")
PI = resolve_bin("pi", "BENCH_PI")
OMP = resolve_bin("omp", "BENCH_OMP")
# Every competitor binary by harness name: preflight() and the manifest read this.
COMPETITORS = {"hermes": HERMES, "opencode": OPENCODE, "pi": PI, "omp": OMP}
# Install dir (for the `size` suite only): the real path mise points at, not
# the shim. Best-effort — None when hermes isn't installed.
try:
    _hv = subprocess.run(["mise", "which", "hermes"], capture_output=True, text=True, timeout=10)
    HERMES_VENV = Path(_hv.stdout.strip()).parent.parent if _hv.returncode == 0 and _hv.stdout.strip() else None
except Exception:
    HERMES_VENV = None

# How to get each competitor, shown by preflight() when one is missing.
INSTALL_HINTS = {
    "hermes": "mise use -g pipx:hermes-agent   (or set BENCH_HERMES=/path/to/hermes)",
    "opencode": "mise use -g opencode           (or set BENCH_OPENCODE=/path/to/opencode)",
    "pi": "mise use -g pi                 (or set BENCH_PI=/path/to/pi)",
    "omp": "see oh-my-pi's install docs    (or set BENCH_OMP=/path/to/omp)",
}
KEY_FILE = Path.home() / ".config" / "construct-bench.key"
JEV_KEY_FILE = Path.home() / ".config" / "construct-bench-jev.key"
# Keys for the web_search backends, `NAME=value` per line, for the construct
# process only. The OS keyring is not reachable from every shell an agent
# drives the bench from; a mode-600 file is, and the tools' sandbox cannot read it.
SEARCH_KEY_FILE = Path.home() / ".config" / "construct-bench-search.env"
SEARCH_KEYS = ("EXA_API_KEY", "BRAVE_API_KEY", "TAVILY_API_KEY")


def read_key(path: Path):
    """A key file holds either the bare key or NAME=key (optionally `export`ed)."""
    return provider.read_key(path)


def read_search_keys(path: Path = None) -> dict:
    """The web_search keys in SEARCH_KEY_FILE ({} when it is absent): lines of
    `NAME=value` (optionally `export`ed or quoted), other names and comments
    ignored. A file other users can read is refused, as with any key."""
    path = path or SEARCH_KEY_FILE
    if not path.exists():
        return {}
    if path.stat().st_mode & 0o077:
        sys.exit(f"{path} is readable by other users; chmod 600 {path}")
    keys = {}
    for line in path.read_text().splitlines():
        m = re.match(r"\s*(?:export\s+)?([A-Z][A-Z0-9_]*)\s*=\s*(.*?)\s*$", line)
        if m and m.group(1) in SEARCH_KEYS and m.group(2).strip("'\""):
            keys[m.group(1)] = m.group(2).strip("'\"")
    return keys


WORK = Path(os.environ.get("BENCH_WORK", tempfile.gettempdir())) / "construct-bench"


# ---------------------------------------------------------------- sandbox
# construct sandboxes itself (Landlock, crates/construct/src/sandbox/mod.rs). The competitor
# harnesses don't, so the bench confines them with bwrap instead — and it does
# so inside their adapters (see Sandboxed), not at the call site, so there is
# no way to launch hermes or opencode unsandboxed by forgetting a wrapper.
# An un-contained agent on a real model searches the disk: one read the bench
# key files. The policy mirrors crates/construct/src/sandbox/mod.rs: writable only inside WORK
# (every bench home and work dir lives there), system paths and toolchains
# read-only, a private /tmp and PID namespace, and no reach to the real $HOME,
# the key files, the construct repo or other processes. Network stays shared so
# the harness can still reach the proxy.
BWRAP = shutil.which("bwrap")
_SYS_RO = ["/usr", "/bin", "/sbin", "/lib", "/lib64", "/etc", "/opt", "/nix", "/run/current-system", "/sys"]
_HOME_RO = [".local/share/mise", ".config/mise", ".local/bin", ".rustup", ".nvm", ".pyenv", ".bun/bin", "go/bin"]
_HOME_RW = [".cargo", ".local/state/mise", ".cache", ".npm", ".bun/install", "go/pkg"]


def bwrap_prefix(cwd: Path, extra_ro=()) -> list:
    """The bwrap argv that a competitor command is launched behind.
    `extra_ro`: more paths bound read-only (the harness's own install)."""
    if not BWRAP:
        if os.environ.get("BENCH_ALLOW_UNSANDBOXED") == "1":
            print("!!! BENCH_ALLOW_UNSANDBOXED=1: launching a competitor harness WITHOUT a sandbox", file=sys.stderr)
            return []
        sys.exit(
            "bwrap not found: hermes/opencode must be sandboxed before a real-model run. "
            "Install bubblewrap, or (never for a real model) set BENCH_ALLOW_UNSANDBOXED=1."
        )
    home = Path.home()
    argv = [BWRAP, "--die-with-parent", "--unshare-pid", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"]
    for p in _SYS_RO:
        argv += ["--ro-bind-try", p, p]
    for rel in _HOME_RO:
        argv += ["--ro-bind-try", str(home / rel), str(home / rel)]
    for rel in _HOME_RW:
        argv += ["--bind-try", str(home / rel), str(home / rel)]
    for p in extra_ro:
        argv += ["--ro-bind-try", str(p), str(p)]
    if tasklib.VENDOR.is_dir():
        argv += ["--ro-bind-try", str(tasklib.VENDOR.resolve()), str(tasklib.VENDOR.resolve())]
    argv += ["--bind", str(WORK), str(WORK)]
    argv += ["--setenv", "TMPDIR", "/tmp", "--chdir", str(cwd), "--"]
    return argv


class Sandboxed:
    """Mixin: every command a harness hands back is already wrapped in bwrap.
    Order matters — put it before Harness in the bases."""

    def wrap(self, cmd: list, cwd) -> list:
        if cwd is None:
            raise ValueError(f"{self.name}: a sandboxed harness needs cwd to confine the run")
        # The binary's own install dir, wherever it lives (~/.opencode/bin,
        # a tern or mise install): outside it the sandbox cannot exec it.
        exe = Path(cmd[0])
        install = {exe.parent, Path(os.path.realpath(exe)).parent}
        return bwrap_prefix(Path(cwd), sorted(install)) + cmd


# ---------------------------------------------------------------- endpoint


class Endpoint:
    """A construct-dev serve process: scripted or forwarding upstream."""

    def __init__(self, dir: Path, script=None, upstream=None, chunk_ms=2, window=None):
        self.dir = dir
        dir.mkdir(parents=True, exist_ok=True)
        self.log = dir / "log.jsonl"
        if self.log.exists():
            self.log.unlink()
        port_file = dir / "port"
        if port_file.exists():
            port_file.unlink()
        args = [str(DEV), "serve", "--log", str(self.log), "--port-file", str(port_file), "--chunk-ms", str(chunk_ms)]
        if script is not None:
            sp = dir / "script.json"
            sp.write_text(json.dumps({"steps": script}))
            args += ["--script", str(sp)]
        if upstream:
            args += ["--upstream", upstream]
        if window:
            args += ["--window", str(window)]
        env = dict(os.environ)
        if upstream:
            try:
                key_args, key_env = provider.auth(upstream, env, KEY_FILE, JEV_KEY_FILE)
            except (ValueError, OSError) as e:
                sys.exit(str(e))
            args += key_args
            env.update(key_env)
            env.setdefault("SECRETSPEC_REASON", "Run the requested Construct benchmark against " + urllib.parse.urlparse(upstream).hostname)
        self.proc = subprocess.Popen(args, stdout=subprocess.DEVNULL, stderr=open(dir / "serve.err", "w"), env=env)
        for _ in range(500):
            if port_file.exists() and port_file.read_text().strip():
                break
            if self.proc.poll() is not None:
                sys.exit("recording proxy failed to start: " + (dir / "serve.err").read_text())
            time.sleep(0.01)
        self.port = int(port_file.read_text())
        self.url = f"http://127.0.0.1:{self.port}/v1"

    def records(self):
        """Complete records only: the budget watcher reads while serve is
        writing, so the last line may be half written."""
        if not self.log.exists():
            return []
        out = []
        for l in self.log.read_text().splitlines():
            try:
                out.append(json.loads(l))
            except ValueError:
                pass
        return out

    def close(self):
        self.proc.terminate()
        try:
            self.proc.wait(5)
        except subprocess.TimeoutExpired:
            self.proc.kill()


# ---------------------------------------------------------------- harnesses


class Harness:
    name = ""
    ready = ""
    # Per task: the model's context window (task.toml `window` or --window),
    # or None for the harness's own default.
    window = None
    # Per task: no web tools. An [external] task replays a public PR, and so
    # does a rust-replay task (construct is public): a model that can search
    # for the upstream fix is not being measured.
    no_web = False

    def __init__(self, home: Path):
        self.home = home

    def env(self):
        return {}

    def configure(self, url, model, upstream=None):
        raise NotImplementedError

    def headless(self, prompt, cont=False, cwd=None, no_learn=False):
        raise NotImplementedError

    def tui(self, cwd=None):
        raise NotImplementedError

    def wrap(self, cmd: list, cwd) -> list:
        """No sandbox by default. construct confines itself; the Sandboxed
        mixin overrides this for harnesses that don't."""
        return cmd

    def full_env(self):
        e = dict(os.environ)
        # nothing from the user's own setup leaks in
        for k in list(e):
            if k.startswith(("OPENAI", "OPENROUTER", "ORCAROUTER", "ANTHROPIC", "TYPESAFE", "CONSTRUCT", "HERMES", "OPENCODE")) or k in (provider.TOKEN_ENV, os.environ.get("BENCH_API_KEY_ENV"), os.environ.get("BENCH_API_KEY_SECRET")):
                del e[k]
        e.update(self.env())
        return e


# Step budget matching bench's 400-request cap so construct/hermes aren't cut off
# at 200 while competitors run to Budget (#452).
DEFAULT_MAX_STEPS = 400


def _has_toml_key(text: str, key: str) -> bool:
    """Whether a TOML fragment already sets top-level `key = ...`."""
    return bool(text and re.search(rf"(?m)^\s*{re.escape(key)}\s*=", text))


class Construct(Harness):
    name = "construct"
    ready = "ask construct"
    jev = False

    seed_skills = False
    # --no-learn: every construct home gets [learn] enabled = false, so a skill
    # written in round 1 cannot help round 3.
    learn = True
    # An arm's [tools] overlay, as the body of an inline table (see --arm).
    tools = ""
    # An arm's top-level config overlay (`cfg:` arms), TOML.
    overlay = ""
    # A fragment written inside the generated [provider] table.
    provider_extra = ""
    # The binary under test; an arm may name another (NAME@BIN), e.g. main's build.
    bin = CONSTRUCT
    # Per run: the task's vars, filled into the arm's overlay as {{name}}
    # (bench/menu.py points an arm's MCP servers at {{outside}}).
    vars = {}
    # Per task: the model's context window (task.toml `window`, or --window), or None.
    window = None
    # Per task: step cap written to config.toml unless overlay/task config sets one.
    max_steps = DEFAULT_MAX_STEPS
    # Per task: no web tools. An [external] or replay task replays a public PR,
    # and a model that can search for the upstream fix is not being measured.
    no_web = False

    def env(self):
        e = {"CONSTRUCT_HOME": str(self.home), "OPENAI_API_KEY": "via-proxy", **read_search_keys()}
        if self.jev and JEV_KEY_FILE.exists():
            e["TYPESAFE_API_KEY"] = read_key(JEV_KEY_FILE)
        else:
            e["CONSTRUCT_JEV"] = "off"
        return e

    def configure(self, url, model, upstream=None):
        self.home.mkdir(parents=True, exist_ok=True)
        cfg = f'base_url = "{url}"\nmodel = "{model}"\n'
        if self.window:
            cfg += f"context_window = {self.window}\n"
        if self.max_steps and not _has_toml_key(self.overlay, "max_steps"):
            cfg += f"max_steps = {self.max_steps}\n"
        if not _has_toml_key(self.overlay, "max_tokens"):
            cfg += f"max_tokens = {COMPETITOR_MAX_TOKENS}\n"
        tools = ", ".join(t for t in (self.tools, 'disabled = ["web_search", "web_fetch"]' if self.no_web else "") if t)
        if tools:
            cfg += f"tools = {{ {tools} }}\n"
        # After every top-level key: an overlay that opens a `[table]` would take
        # the keys written below it, and `disabled` web tools would stay on.
        if self.overlay:
            cfg += tasklib.fill(self.overlay, self.vars) + "\n"
        if not self.learn:
            cfg += "\n[learn]\nenabled = false\n"
        provider_lines = []
        if upstream and "openrouter.ai" in upstream:
            # The proxy hides the host, so name the dialect: it decides the
            # cache breakpoints.
            provider_lines.append('dialect = "openrouter"')
        if self.provider_extra:
            provider_lines.append(self.provider_extra)
        if provider_lines:
            cfg += "\n[provider]\n" + "\n".join(provider_lines) + "\n"
        (self.home / "config.toml").write_text(cfg)
        skills = self.home / "skills"
        if self.seed_skills and not skills.exists():
            # A realistic existing library (bench/jev/library.json): the
            # skill index has something to choose from, or to choose wrongly.
            lib = json.loads((ROOT / "bench" / "jev" / "library.json").read_text())
            for name, desc in lib["skills"].items():
                d = skills / name
                d.mkdir(parents=True)
                (d / "SKILL.md").write_text(f"---\nname: {name}\ndescription: {desc}\n---\n\n# {name}\n\n1. Follow the team runbook for this.\n")

    def headless(self, prompt, cont=False, cwd=None, no_learn=False):
        return [str(self.bin), "run"] + (["--no-learn"] if no_learn else []) + (["-c"] if cont else []) + [prompt]

    def tui(self, cwd=None):
        return [str(self.bin)]


class ConstructJev(Construct):
    """construct with the TypeSafe key: Jev gates learning (ADR 0081)."""

    name = "construct-jev"
    jev = True


class Hermes(Sandboxed, Harness):
    name = "hermes"
    ready = "❯"
    max_steps = DEFAULT_MAX_STEPS

    def env(self):
        return {"HERMES_HOME": str(self.home)}

    def configure(self, url, model, upstream=None):
        self.home.mkdir(parents=True, exist_ok=True)
        (self.home / "config.yaml").write_text(
            f"model:\n  provider: custom\n  default: {model}\n  base_url: {url}\n  api_key: via-proxy\n"
            # same step budget as construct, so long tasks can finish
            f"agent:\n  max_turns: {self.max_steps}\n"
        )

    def headless(self, prompt, cont=False, cwd=None, no_learn=False):
        return self.wrap([str(HERMES), "--yolo"] + (["-c"] if cont else []) + ["-z", prompt], cwd)

    def tui(self, cwd=None):
        return self.wrap([str(HERMES)], cwd)


# A competitor told nothing about the model guesses its limits (pi and Oh My
# Pi: a 128k window and a 16k output cap, which a thinking model's turn can
# pass). Each gets the task's window, or this one, and the same output cap.
# BENCH_MAX_TOKENS overrides the cap, and then construct gets it too, so a
# window sweep (bench/context_sweep.py) holds output constant for everyone.
COMPETITOR_WINDOW = 131_072
COMPETITOR_MAX_TOKENS = int(os.environ.get("BENCH_MAX_TOKENS") or 32_768)


def home_env(h: Path) -> dict:
    """HOME and the XDG dirs inside the bench home: a competitor reads none of
    the user's own config, models, skills or sessions."""
    return {
        "HOME": str(h),
        "XDG_CONFIG_HOME": str(h / "config"),
        "XDG_DATA_HOME": str(h / "data"),
        "XDG_CACHE_HOME": str(h / "cache"),
        "XDG_STATE_HOME": str(h / "state"),
    }


class Opencode(Sandboxed, Harness):
    name = "opencode"
    ready = "Ask anything"

    def env(self):
        return home_env(self.home)

    def configure(self, url, model, upstream=None):
        d = self.home / "config" / "opencode"
        d.mkdir(parents=True, exist_ok=True)
        cfg = {
            "$schema": "https://opencode.ai/config.json",
            "provider": {
                "bench": {
                    "npm": "@ai-sdk/openai-compatible",
                    "name": "bench",
                    "options": {"baseURL": url, "apiKey": "via-proxy"},
                    "models": {model: {"name": model, "tool_call": True, "limit": {"context": self.window or COMPETITOR_WINDOW, "output": COMPETITOR_MAX_TOKENS}}},
                }
            },
            "model": f"bench/{model}",
            "small_model": f"bench/{model}",
            "autoupdate": False,
            "share": "disabled",
        }
        if self.no_web:
            cfg["permission"] = {"webfetch": "deny", "websearch": "deny"}
        (d / "opencode.json").write_text(json.dumps(cfg, indent=1))

    def headless(self, prompt, cont=False, cwd=None, no_learn=False):
        return self.wrap([str(OPENCODE), "run", "--auto"] + (["-c"] if cont else []) + [prompt], cwd)

    def tui(self, cwd=None):
        return self.wrap([str(OPENCODE)], cwd)


class PiFamily(Sandboxed, Harness):
    """pi and its fork Oh My Pi: a `bench` provider on the recording endpoint,
    HOME inside the bench home so nothing from the user's own setup (models,
    skills, extensions, sessions) is read."""

    exe = None

    def env(self):
        return home_env(self.home)

    def model_entry(self, model):
        return {"id": model, "name": model, "contextWindow": self.window or COMPETITOR_WINDOW, "maxTokens": COMPETITOR_MAX_TOKENS}

    def configure(self, url, model, upstream=None):
        self.model = model
        self.write_config(url, model)

    def write_config(self, url, model):
        raise NotImplementedError

    def headless(self, prompt, cont=False, cwd=None, no_learn=False):
        return self.wrap([str(self.exe), *self.flags(), "--provider", "bench", "--model", self.model] + (["-c"] if cont else []) + [prompt], cwd)

    def tui(self, cwd=None):
        return self.wrap([str(self.exe)], cwd)


class Pi(PiFamily):
    name = "pi"
    exe = PI

    def env(self):
        return {**super().env(), "PI_CODING_AGENT_DIR": str(self.home / "agent")}

    def write_config(self, url, model):
        d = self.home / "agent"
        d.mkdir(parents=True, exist_ok=True)
        cfg = {"providers": {"bench": {"baseUrl": url, "api": "openai-completions", "apiKey": "via-proxy", "models": [self.model_entry(model)]}}}
        (d / "models.json").write_text(json.dumps(cfg, indent=1))

    def flags(self):
        # --offline: no catalog fetch from pi.dev at startup.
        return ["-p", "--offline"]


class Omp(PiFamily):
    name = "omp"
    exe = OMP

    def write_config(self, url, model):
        d = self.home / ".omp" / "agent"
        d.mkdir(parents=True, exist_ok=True)
        # JSON is YAML: both files are read as YAML. A local engine may not
        # enforce a named tool_choice (tensorfold ends the stream with
        # StructuresUnsupported), and omp forces one for its `respond` calls;
        # with these off it sends "auto", as a local-endpoint omp setup does.
        compat = {"supportsToolChoice": False, "supportsForcedToolChoice": False}
        models = {"providers": {"bench": {"baseUrl": url, "api": "openai-completions", "auth": "none", "compat": compat, "models": [self.model_entry(model)]}}}
        (d / "models.yml").write_text(json.dumps(models, indent=1))
        cfg = {"modelRoles": {"default": f"bench/{model}"}, "update": {"auto": False}}
        if self.no_web:
            cfg |= {"web_search": {"enabled": False}, "fetch": {"enabled": False}, "browser": {"enabled": False}}
        (d / "config.yml").write_text(json.dumps(cfg, indent=1))

    def flags(self):
        # --offline keeps its side calls (titles, judge, spotlight) on the
        # bench endpoint; --no-title drops the title call altogether.
        return ["-p", "--auto-approve", "--offline", "--no-title"]


HARNESSES = {"construct": Construct, "hermes": Hermes, "opencode": Opencode}
# Variants, only run when named with --harness.
VARIANTS = {"construct-jev": ConstructJev, "pi": Pi, "omp": Omp}
# Arms from --arm: construct with a config overlay (and maybe another binary), by arm name.
ARMS = {}


def parse_arm(spec: str):
    """`NAME[@BIN]:OVERLAY` -> (name, {"tools", "cfg", "bin"}). OVERLAY is
    the body of the [tools] table as an inline table, e.g.
    ddg:'web={search="ddg"}', or with a `cfg:`
    prefix top-level TOML, e.g. aging:'cfg:compaction = { age_rounds = 16 }'.
    BIN runs another construct build, e.g. main@/var/tmp/main/construct: ."""
    import tomllib

    head, sep, body = spec.partition(":")
    name, _, bin = head.partition("@")
    if not sep or not re.fullmatch(r"[A-Za-z0-9_.-]+", name):
        sys.exit(f"--arm {spec!r}: expected NAME[@BIN]:TOOLS, e.g. ddg:'web={{search=\"ddg\"}}'")
    if name in HARNESSES or name in VARIANTS:
        sys.exit(f"--arm {name}: that name is a harness")
    if bin and not Path(bin).is_file():
        sys.exit(f"--arm {name}: no binary at {bin}")
    arm = {"tools": "", "cfg": "", "bin": bin}
    key, toml = ("cfg", body[4:]) if body.startswith("cfg:") else ("tools", body)
    try:
        tomllib.loads(toml if key == "cfg" else f"tools = {{ {toml} }}")
    except Exception as e:
        sys.exit(f"--arm {name}: {toml!r} is not valid TOML here: {e}")
    arm[key] = toml
    return name, arm


def make_harness(name: str, home: Path):
    if name in ARMS:
        h = Construct(home)
        arm = ARMS[name]
        h.name, h.tools, h.overlay = name, arm["tools"], arm["cfg"]
        if arm["bin"]:
            h.bin = Path(arm["bin"])
        return h
    return {**HARNESSES, **VARIANTS}[name](home)


# ---------------------------------------------------------------- helpers


def tree_rss_kb(pid):
    """RSS of a process and all its descendants, in KiB."""
    total = 0
    pids = [pid]
    seen = set()
    while pids:
        p = pids.pop()
        if p in seen:
            continue
        seen.add(p)
        try:
            for line in open(f"/proc/{p}/status"):
                if line.startswith("VmRSS:"):
                    total += int(line.split()[1])
                    break
            for t in os.listdir(f"/proc/{p}/task"):
                try:
                    pids += [int(c) for c in open(f"/proc/{p}/task/{t}/children").read().split()]
                except OSError:
                    pass
        except OSError:
            pass
    return total


def run(cmd, env, cwd, timeout=900, sample=False, stop_when=None):
    """Run a command; optionally sample its process-tree RSS every 50ms.
    `stop_when` is polled every half second; when it returns a reason, the
    run's process group is killed and the reason returned as `stopped`."""
    t0 = time.perf_counter()
    # PWD must agree with cwd: opencode resolves the directory it works in
    # from $PWD, and an inherited one points the agent at another repo.
    env = {**env, "PWD": str(cwd)}
    # stdin must be closed: a harness that reads piped stdin as part of the
    # prompt waits for EOF, and an inherited open pipe never sends one.
    # PWD must match cwd: opencode takes its working directory (and which
    # AGENTS.md to load) from $PWD, not getcwd().
    env = dict(env, PWD=str(cwd))
    p = subprocess.Popen(cmd, env=env, cwd=cwd, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
    samples = []
    stopped = []
    stop = threading.Event()

    def sampler():
        last_poll = 0.0
        while not stop.is_set():
            if sample:
                rss = tree_rss_kb(p.pid)
                if rss:
                    samples.append((time.perf_counter() - t0, rss))
            if stop_when and time.perf_counter() - last_poll >= 0.5:
                last_poll = time.perf_counter()
                reason = stop_when()
                if reason:
                    stopped.append(reason)
                    try:
                        os.killpg(p.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                    return
            stop.wait(0.05)

    th = threading.Thread(target=sampler, daemon=True)
    if sample or stop_when:
        th.start()
    try:
        out, err = p.communicate(timeout=timeout)
        timed_out = False
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)
        out, err = p.communicate()
        timed_out = True
    stop.set()
    if sample or stop_when:
        th.join()
    return {
        "rc": p.returncode,
        "timed_out": timed_out,
        "wall_s": time.perf_counter() - t0,
        "stdout": out.decode(errors="replace")[-4000:],
        "stderr": err.decode(errors="replace")[-4000:],
        "rss": samples,
        "stopped": stopped[0] if stopped else None,
    }


def wait_for_learners(timeout=300, home=None):
    """construct hands its learning pass to a detached process; let it finish
    so its traffic doesn't overlap the next run. With `home`, only learners
    of that CONSTRUCT_HOME count, so parallel benches don't wait on each other."""
    t0 = time.time()
    while time.time() - t0 < timeout:
        r = subprocess.run(["pgrep", "-f", f"{CONSTRUCT} learn"], capture_output=True, text=True)
        pids = r.stdout.split()
        # /proc carries a process's environment; macOS has no /proc and the
        # bench lock already keeps one run at a time here.
        if home is not None and Path("/proc").exists():
            pids = [p for p in pids if f"CONSTRUCT_HOME={home}\0" in _environ(p)]
        if not pids:
            return
        time.sleep(0.5)


def _environ(pid):
    try:
        return Path(f"/proc/{pid}/environ").read_bytes().decode(errors="replace")
    except OSError:
        return ""


def du(path):
    path = Path(path)
    if not path.exists():
        return 0
    if path.is_file():
        return path.stat().st_size
    total = 0
    for root, _, files in os.walk(path):
        for f in files:
            fp = os.path.join(root, f)
            if not os.path.islink(fp):
                try:
                    total += os.stat(fp).st_size
                except OSError:
                    pass
    return total


def stats(xs):
    xs = sorted(x for x in xs if x is not None)
    if not xs:
        return None
    p = lambda q: xs[min(len(xs) - 1, int(round(q * (len(xs) - 1))))]
    return {"n": len(xs), "median": statistics.median(xs), "p10": p(0.1), "p90": p(0.9), "min": xs[0], "max": xs[-1], "mean": statistics.mean(xs)}


STARTED = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
# Every harness home a suite configured, by name: save() asks each what it is.
SEEN = {}


def git_state(cwd=ROOT):
    sha = subprocess.run(["git", "rev-parse", "HEAD"], cwd=cwd, capture_output=True, text=True).stdout.strip()
    dirty = bool(subprocess.run(["git", "status", "--porcelain"], cwd=cwd, capture_output=True, text=True).stdout.strip())
    return sha, dirty


def harness_manifest(h):
    """construct describes itself (`construct manifest`, read with this home's
    config); a competitor gives its version."""
    try:
        if isinstance(h, Construct):
            r = subprocess.run([str(h.bin), "manifest"], env=h.full_env(), capture_output=True, text=True, timeout=60)
            return {**json.loads(r.stdout), "bin": str(h.bin)}
        exe = COMPETITORS.get(h.name)
        r = subprocess.run([str(exe), "--version"], capture_output=True, text=True, timeout=30, stdin=subprocess.DEVNULL)
        return {"version": (r.stdout or r.stderr).strip()[:200], "path": str(exe)}
    except Exception as e:
        return {"error": str(e)[:200]}


def manifest(model=None):
    """What produced a result. A result without one is not citable."""
    sha, dirty = git_state()
    return {
        "harnesses": {n: harness_manifest(h) for n, h in SEEN.items()},
        "dev_git_sha": sha,
        "dev_dirty": dirty,
        "model": model,
        "bench_py_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
        "host": platform.node(),
        "started": STARTED,
    }


def save(suite, data):
    RESULTS.mkdir(parents=True, exist_ok=True)
    path = RESULTS / f"{suite}-{time.strftime('%Y%m%d-%H%M%S')}.json"
    data = {"manifest": manifest(data.get("model")), **data}
    path.write_text(json.dumps(data, indent=1))
    print(f"saved {path}")
    return path


def fresh_homes(names, tag):
    base = WORK / tag
    if base.exists():
        shutil.rmtree(base)
    homes = {n: make_harness(n, base / n / "home") for n in names}
    SEEN.update(homes)
    return homes


def order(names, r):
    xs = list(names)
    random.Random(r).shuffle(xs)
    return xs


STALLS = {}
# Runs re-run because the provider failed under them, by harness.
INVALID = {}


def is_side(rec) -> bool:
    """A summary or another tool-less call, not the agent's own step. The
    proxy marks it `side`; a log written before it did only has the request's
    `n_tools`, which says the same thing. A record that names neither is
    treated as the agent's: it is not evidence of a side call."""
    if rec.get("side"):
        return True
    return "n_tools" in rec and not rec["n_tools"]


def request_counts(recs) -> tuple:
    """(requests, agent_requests): everything the proxy answered, and the
    agent's own steps among them."""
    return len(recs), sum(1 for r in recs if not is_side(r))


def provider_failures(recs) -> int:
    """Upstream answers that were the provider's failure, not the harness's:
    a 5xx, or a 200 stream that ended with no usage and no finish reason (an
    in-stream error such as OpenRouter's "Provider returned an empty
    response"). A window rejection or client-initiated stream abort (such as a
    thinking-loop cut) is not a provider failure."""
    bad = 0
    for r in recs:
        if r.get("window_rejected") or r.get("client_aborted") or is_side(r):
            continue
        st = r.get("status") or 200
        if st >= 500 or (st == 200 and r.get("usage") is None and r.get("finish_reason") is None):
            bad += 1
    return bad


# construct's words for hitting max_steps (agent.rs): recorded in both the
# journal `error` event and stderr, not caught by Budget's proxy poll (#452).
MAX_STEPS_RE = re.compile(r"stopped after \d+ steps \(max_steps\)")


def max_steps_stopped(turns, home: Path = None, since: float = 0):
    """Return the max_steps termination reason if any turn hit construct's step
    cap (from stderr or the journal), else None."""
    for t in turns:
        m = MAX_STEPS_RE.search(t.get("stderr_tail") or "")
        if m:
            return m.group(0)
    if home is not None:
        for rs in journal.raw_sessions(home, since):
            for ty, at, p in rs:
                if ty == "error" and at >= since * 1000:
                    msg = p.get("message") or ""
                    if "(max_steps)" in msg:
                        return msg
    return None


def resolve_stopped(turns, home: Path = None, since: float = 0):
    """Budget stop reason if polled, else a max_steps stop from stderr/journal."""
    reason = next((t["stopped"] for t in turns if t.get("stopped")), None)
    if reason:
        return reason
    reason = max_steps_stopped(turns, home=home, since=since)
    if reason and turns:
        for t in reversed(turns):
            if MAX_STEPS_RE.search(t.get("stderr_tail") or ""):
                t["stopped"] = reason
                return reason
        turns[-1]["stopped"] = reason
    return reason


# construct's words for an `error` chunk inside a 200 stream (llm/stream.rs).
# The proxy's record of that request can still look complete, so only the
# harness's own exit tells it apart.
STREAM_ERROR = "model endpoint error:"


def run_provider_failures(main, turns) -> int:
    """provider_failures for one run, given its main records and its turns.
    A turn the bench killed at its timeout cuts its own last stream short:
    that request is the bench's doing, not a provider failure to retry. A
    turn that construct ended on an in-stream provider error is one."""
    killed = any(t["timed_out"] for t in turns)
    bad = provider_failures(main[:-1] if killed else main)
    # A run that ended on a rate limit (OpenRouter's free daily cap answers
    # 429 to everything) was stopped by the provider, not finished by the
    # model; a 429 the harness retried past is the provider's noise.
    agent = [r for r in main if not is_side(r)]
    if agent and agent[-1].get("status") == 429:
        bad += 1
    return bad + sum(1 for t in turns if STREAM_ERROR in (t.get("stderr_tail") or ""))


def with_stall_retry(name, fn, retries=1):
    """opencode sometimes hangs at startup before contacting the model. Count
    that as a stall (reported) and retry; timed results only come from runs
    that reached the model."""
    for attempt in range(retries + 1):
        out = fn()
        if out is not None:
            return out
        STALLS[name] = STALLS.get(name, 0) + 1
        print(f"  {name}: stalled before any model request (attempt {attempt + 1})")
    return None


def tool_gaps(records):
    """Gap between a response that ended in tool calls and the next request:
    the harness's own overhead to run the tools and build the next call."""
    rs = [r for r in records if not is_side(r) and "t_arrive" in r]
    gaps = []
    for a, b in zip(rs, rs[1:]):
        if a.get("resp_tool_calls") and "t_end" in a:
            gaps.append(b["t_arrive"] - a["t_end"])
    return gaps


# ---------------------------------------------------------------- suites


def suite_size(args):
    out = {}
    out["construct"] = {"install": du(CONSTRUCT), "parts": {"binary": du(CONSTRUCT)}}
    if HERMES_VENV:
        py = Path(os.path.realpath(HERMES_VENV / "bin" / "python")).parent.parent
        out["hermes"] = {"install": du(HERMES_VENV) + du(py), "parts": {"venv": du(HERMES_VENV), "python": du(py)}}
    if OPENCODE:
        out["opencode"] = {"install": du(OPENCODE), "parts": {"binary": du(OPENCODE)}}
    # What a first run adds to a fresh home (bundled skills, npm packages...).
    # Only harnesses that were asked for and are installed (measured above).
    homes = fresh_homes([n for n in (args.harness or HARNESSES) if n in out], "size")
    ep = Endpoint(WORK / "size" / "ep", script=[])
    work = WORK / "size" / "work"
    work.mkdir(parents=True, exist_ok=True)
    for name, h in homes.items():
        h.configure(ep.url, "mock-model")
        r = run(h.headless("say hi", cwd=work), h.full_env(), work, timeout=300)
        wait_for_learners()
        out[name]["fresh_home_after_first_run"] = du(h.home)
        out[name]["first_run_s"] = r["wall_s"]
        out[name]["first_run_rc"] = r["rc"]
    ep.close()
    for name, v in out.items():
        print(f"{name:10} install {v['install']/1e6:8.1f} MB   home after first run {v.get('fresh_home_after_first_run',0)/1e6:7.1f} MB")
    save("size", out)


def suite_frame(args):
    names = args.harness
    homes = fresh_homes(names, "frame")
    ep = Endpoint(WORK / "frame" / "ep", script=[])
    work = WORK / "frame" / "work"
    work.mkdir(parents=True, exist_ok=True)
    for h in homes.values():
        h.configure(ep.url, "mock-model")
    results = {n: [] for n in names}

    def once(h):
        env_args = []
        for k, v in h.env().items():
            env_args += ["--env", f"{k}={v}"]
        script = f'wait "{h.ready}" 30000\n'
        r = subprocess.run(
            [str(DEV), "drive", "--metrics", "--cols", "120", "--rows", "36", "--cwd", str(work)] + env_args + ["--"] + h.tui(cwd=work),
            input=script.encode(),
            capture_output=True,
            timeout=60,
        )
        if r.returncode != 0:
            return {"error": r.stderr.decode()[-500:]}
        m = json.loads(r.stdout.decode().strip().splitlines()[-1])
        return {"first_output_ms": m["first_output_ms"], "first_frame_ms": m["first_frame_ms"], "ready_ms": m["waits"][0]["ms"]}

    for n in names:  # warm-up: first-run setup, disk cache
        once(homes[n])
        time.sleep(0.5)
    for r in range(args.rounds):
        for n in order(names, r):
            m = once(homes[n])
            results[n].append(m)
            print(f"round {r} {n:10} {m}")
            time.sleep(0.3)
    ep.close()
    summary = {n: {k: stats([x.get(k) for x in v]) for k in ("first_output_ms", "first_frame_ms", "ready_ms")} for n, v in results.items()}
    for n, s in summary.items():
        print(f"{n:10} first frame median {s['first_frame_ms']['median']:8.1f} ms   ready median {s['ready_ms']['median']:8.1f} ms")
    save("frame", {"rounds": args.rounds, "raw": results, "summary": summary})


def tool_script(calls):
    steps = []
    for i in range(calls):
        steps.append({"call": "read", "args": {"path": "data.txt"}})
        steps.append({"call": "shell", "args": {"command": "echo hi"}})
    steps.append({"text": "done"})
    return steps


def suite_tools(args):
    names = args.harness
    homes = fresh_homes(names, "tools")
    results = {n: {"read": [], "shell": [], "wall": [], "stalled": 0} for n in names}

    def once(name, h, r):
        ep = Endpoint(WORK / "tools" / name / f"ep{r}", script=tool_script(args.calls))
        h.configure(ep.url, "mock-model")
        work = WORK / "tools" / name / f"work{r}"
        work.mkdir(parents=True, exist_ok=True)
        (work / "data.txt").write_text("".join(f"line {i}: the quick brown fox\n" for i in range(60)))
        res = run(h.headless("go", cwd=work), h.full_env(), work, timeout=180)
        wait_for_learners()
        recs = ep.records()
        ep.close()
        main = [x for x in recs if not is_side(x)]
        gaps = tool_gaps(recs)
        # steps alternate read, shell
        return res, gaps[0::2], gaps[1::2], len(main)

    for n in names:
        once(n, homes[n], "warm")
    for r in range(args.rounds):
        for n in order(names, r):
            res, rg, sg, nreq = once(n, homes[n], r)
            if nreq == 0:
                results[n]["stalled"] += 1
                print(f"round {r} {n:10} STALLED: no model request within {res['wall_s']:.0f}s (rc={res['rc']}, timed_out={res['timed_out']})")
                continue
            results[n]["read"] += rg
            results[n]["shell"] += sg
            results[n]["wall"].append(res["wall_s"])
            ok = nreq >= 2 * args.calls + 1  # extra = background learning requests
            med = lambda xs: f"{stats(xs)['median']:.1f}" if xs else "-"
            print(f"round {r} {n:10} rc={res['rc']} requests={nreq}{'' if ok else ' (UNEXPECTED)'} read med {med(rg)}ms shell med {med(sg)}ms wall {res['wall_s']:.1f}s")
    summary = {n: {k: (stats(v) if isinstance(v, list) else v) for k, v in d.items()} for n, d in results.items()}
    for n, s in summary.items():
        if s["read"] and s["shell"]:
            print(f"{n:10} read p50 {s['read']['median']:7.1f} p90 {s['read']['p90']:7.1f} | shell p50 {s['shell']['median']:7.1f} p90 {s['shell']['p90']:7.1f} ms  stalled runs {s['stalled']}")
        else:
            print(f"{n:10} no completed runs (stalled {s['stalled']})")
    save("tools", {"rounds": args.rounds, "calls": args.calls, "raw": results, "summary": summary})


def memory_script(steps, corpus):
    files = sorted(str(p.relative_to(corpus)) for p in corpus.rglob("*.ts") if p.stat().st_size > 4000)[: steps]
    out = []
    patterns = ["export", "function", "Effect", "import", "const", "async"]
    for i in range(steps):
        k = i % 3
        if k == 0:
            out.append({"call": "read", "args": {"path": files[i % len(files)]}, "delay_ms": 40})
        elif k == 1:
            out.append({"call": "grep", "args": {"pattern": patterns[i % len(patterns)]}, "delay_ms": 40})
        else:
            out.append({"call": "shell", "args": {"command": f"ls -la {Path(files[i % len(files)]).parent}"}, "delay_ms": 40})
    out.append({"text": "done"})
    return out


def suite_memory(args):
    names = args.harness
    homes = fresh_homes(names, "memory")
    corpus = ROOT / "research" / "src" / "opencode" / "packages" / "core"
    results = {n: [] for n in names}

    def once(name, h, r):
        work = WORK / "memory" / name / f"work{r}"
        if work.exists():
            shutil.rmtree(work)
        shutil.copytree(corpus, work, ignore=shutil.ignore_patterns("node_modules"))
        ep = Endpoint(WORK / "memory" / name / f"ep{r}", script=memory_script(args.steps, corpus))
        h.configure(ep.url, "mock-model")
        res = run(h.headless("explore this package", cwd=work), h.full_env(), work, timeout=300, sample=True)
        wait_for_learners()
        recs = ep.records()
        ep.close()
        rss = [kb for _, kb in res["rss"]]
        main = [x for x in recs if not is_side(x)]
        if not main:
            return None
        return {
            "rc": res["rc"],
            "wall_s": res["wall_s"],
            "requests": len(main),
            "peak_mb": max(rss) / 1024 if rss else None,
            "mean_mb": statistics.mean(rss) / 1024 if rss else None,
            "last_req_kb": main[-1]["req_bytes"] / 1024 if main else None,
            "series": res["rss"][:: max(1, len(res["rss"]) // 200)],
        }

    for n in names:
        with_stall_retry(n, lambda: once(n, homes[n], "warm"))
        print(f"warm-up {n} done")
    for r in range(args.rounds):
        for n in order(names, r):
            m = with_stall_retry(n, lambda: once(n, homes[n], r))
            if m is None:
                continue
            results[n].append(m)
            print(f"round {r} {n:10} rc={m['rc']} requests={m['requests']} peak {m['peak_mb']:.0f} MB mean {m['mean_mb']:.0f} MB wall {m['wall_s']:.1f}s last request {m['last_req_kb']:.0f} KB")
    summary = {n: {k: stats([x[k] for x in v]) for k in ("peak_mb", "mean_mb", "wall_s", "last_req_kb")} for n, v in results.items()}
    save("memory", {"rounds": args.rounds, "steps": args.steps, "raw": results, "summary": summary, "stalls": STALLS})


# ---------------------------------------------------------------- real tasks
# Each task is a directory in bench/tasks/ (see tasklib.py): turns, a fixture,
# a budget and a check.sh that scores the work dir. `task` runs any set of
# them; `discovery` and `loop` drive one task each with their own protocol.


def session_facts(home: Path, since: float):
    """Tool calls from construct sessions active after `since`.
    (run() keeps only the tail of stdout, so don't parse events from it.)"""
    calls = []
    for session in journal.sessions(home, since):
        for d in session:
            for c in (d.get("message") or {}).get("tool_calls") or []:
                calls.append({"name": c["function"]["name"], "args": c["function"]["arguments"]})
    return calls


def assert_no_keys(root: Path):
    """Stop the bench if a run's logs contain one of the bench keys: it means
    an agent read a key file or the environment and sent it upstream."""
    files = [KEY_FILE, JEV_KEY_FILE]
    if os.environ.get("BENCH_API_KEY_FILE"):
        files.append(Path(os.environ["BENCH_API_KEY_FILE"]))
    keys = [read_key(f) for f in files if f.exists()]
    keys += [os.environ.get(name, "") for name in ("ORCAROUTER_API_KEY", os.environ.get("BENCH_API_KEY_ENV", ""), os.environ.get("BENCH_API_KEY_SECRET", ""))]
    keys = [k for k in keys + list(read_search_keys().values()) if len(k) > 12]
    for dp, _, files in os.walk(root):
        for n in files:
            p = Path(dp) / n
            try:
                t = p.read_text(errors="ignore")
            except OSError:
                continue
            if any(k in t for k in keys):
                sys.exit(f"KEY LEAK: a bench key appears in {p}; stop, redact it and rotate the key")


def usage_of(x, k):
    return (x.get("usage") or {}).get(k) or 0


def cache_metrics(recs):
    """Cache reads, writes, hit rate and $ over a run's records, from the
    usage each provider reported (DeepSeek names hits differently). Cost is
    None unless the provider reported one."""
    prompt = cached = written = 0
    costs = []
    for x in recs:
        u = x.get("usage") or {}
        d = u.get("prompt_tokens_details") or {}
        prompt += u.get("prompt_tokens") or 0
        cached += d.get("cached_tokens") or u.get("prompt_cache_hit_tokens") or 0
        written += d.get("cache_write_tokens") or 0
        cost = provider.cost(u)
        if cost is not None:
            costs.append(cost)
    return {
        "cached_tokens": cached,
        "cache_write_tokens": written,
        "cache_hit_rate": cached / prompt if prompt else None,
        "cost_usd": sum(costs) if costs else None,
    }


def cache_stats(v):
    return {k: stats([x.get(k) for x in v]) for k in ("cached_tokens", "cache_write_tokens", "cache_hit_rate", "cost_usd")}


def scripted_steps(path):
    """A scripted model's steps from a file ({"steps": [...]} or the list), or
    None for a real model. A dry run of a task's plumbing costs nothing."""
    if not path:
        return None
    data = json.loads(Path(path).read_text())
    return data["steps"] if isinstance(data, dict) else data


def context_strategy(home: Path) -> str:
    """The home's `[context] strategy`; `compact` when it says nothing, which
    is what a config this bench cannot parse leaves it as."""
    import tomllib

    try:
        cfg = tomllib.loads((home / "config.toml").read_text())
    except (OSError, ValueError):
        return "compact"
    return (cfg.get("context") or {}).get("strategy", "compact")


def final_message(ended: str, text):
    """The agent's last words in the run: what it says it did, for the judge
    (docs/rust-eval.md) to hold against the diff. None unless its last turn
    finished: a run killed at the wall cap, stopped at `max_steps`, or ended on
    an error leaves only narration before the tool call that never returned
    (#484). `ended` in the result says which of those it was."""
    return text if ended == "finished" else None


def run_ended(stopped, turns, journal_ended: str) -> str:
    """How a run ended: the budget or step stop the bench polled, a wall-cap
    kill of its last turn, a crash, or what construct's journal says of the
    turn (#469, #481, #484)."""
    if stopped:
        return "max_steps" if "max_steps" in stopped else "budget"
    last = turns[-1] if turns else {}
    if last.get("timed_out"):
        return "wall"
    if journal_ended == "open" and last.get("rc") not in (0, None):
        return "crashed"
    return journal_ended


def suite_task(args):
    names = args.harness
    tasks = [tasklib.load(t) for t in args.tasks]
    homes = fresh_homes(names, "task")
    results = {n: [] for n in names}

    def once(name, h, task, r):
        base = WORK / "task" / name / task.name / f"r{r}"
        work = base / "work"
        vars = {**tasklib.make_vars(task), "outside": str(base / "outside")}
        tasklib.seed_outside(task, base / "outside", vars)
        tasklib.materialize(task, work, vars)
        window = task.window if args.window is None else (args.window or None)
        upstream = None if args.script else args.upstream
        ep = Endpoint(base / "ep", script=scripted_steps(args.script), upstream=upstream, window=window)
        task_max = task.budget.get("max_requests")
        step_cap = max(DEFAULT_MAX_STEPS, task_max) if task_max else DEFAULT_MAX_STEPS
        h.window = window
        h.no_web = bool(task.external) or "replay" in task.spec
        if isinstance(h, Construct):
            h.vars = vars
            h.max_steps = None if _has_toml_key(task.config, "max_steps") else step_cap
        elif isinstance(h, Hermes):
            h.max_steps = step_cap
        h.configure(ep.url, args.model, upstream=upstream)
        tasklib.seed_home(task, h.home, vars)
        vendor_cfg = tasklib.write_vendor_config(WORK) if task.git else None
        if isinstance(h, Construct) and task.config:
            # Tables go last: the keys configure() wrote stay top-level.
            with (h.home / "config.toml").open("a") as f:
                f.write("\n" + tasklib.fill(task.config, vars) + "\n")
        if isinstance(h, Construct) and vendor_cfg is not None:
            # Allow Landlock/Seatbelt to read the work-root `.cargo/config.toml`
            # and the bench-owned vendor directory (#452).
            extra = [str(vendor_cfg.resolve()), str(tasklib.VENDOR.resolve())]
            cfg_path = h.home / "config.toml"
            text = cfg_path.read_text()
            if "[sandbox]" not in text:
                text += f"\n[sandbox]\nallow_read = {json.dumps(extra)}\n"
            else:
                m = re.search(r"(?m)^allow_read\s*=\s*\[([^\]]*)\]", text)
                if m:
                    add = ", ".join(json.dumps(p) for p in extra)
                    inner = m.group(1).strip()
                    rep = f"allow_read = [{inner}, {add}]" if inner else f"allow_read = [{add}]"
                    text = text[: m.start()] + rep + text[m.end() :]
                else:
                    text = text.replace("[sandbox]\n", f"[sandbox]\nallow_read = {json.dumps(extra)}\n", 1)
            cfg_path.write_text(text)
        budget = tasklib.Budget(task, ep)
        turns, stopped = [], None
        t0 = time.time()
        for i, prompt in enumerate(task.turns):
            prompt = tasklib.fill(prompt, vars)
            for attempt in range(2):
                before = len(ep.records())
                res = run(h.headless(prompt, cont=i > 0, cwd=work), h.full_env(), work, timeout=args.timeout or task.timeout_s, sample=True, stop_when=budget)
                if len(ep.records()) > before or res["stopped"]:
                    break
                STALLS[name] = STALLS.get(name, 0) + 1
                print(f"  {name}: turn {i + 1} stalled before any model request (attempt {attempt + 1})")
            rss = [kb for _, kb in res["rss"]]
            turns.append({
                "rc": res["rc"],
                "timed_out": res["timed_out"],
                "stopped": res["stopped"],
                "wall_s": res["wall_s"],
                "peak_mb": max(rss) / 1024 if rss else None,
                "stdout_tail": res["stdout"][-600:],
                "stderr_tail": res["stderr"][-600:],
            })
            if res["stopped"]:
                stopped = res["stopped"]
                print(f"  {name}: {task.name} turn {i + 1} {stopped}")
                break
            tasklib.after_turn(task, i + 1, work)
        # the detached learning pass belongs to this run's token bill too
        t_learn0 = time.time()
        wait_for_learners()
        learn_s = time.time() - t_learn0
        recs = ep.records()
        ep.close()
        assert_no_keys(base)
        if not stopped:
            stopped = resolve_stopped(turns, h.home if isinstance(h, Construct) else None, t0)
        # How the run ended, so a pass from a killed run does not read like a
        # finished one (#469, #481, #484). Construct's journal knows whether
        # its last turn actually ended; a wall cap kills the process mid-turn
        # and leaves no `turn_end`.
        how, message = journal.run_end(h.home, t0) if isinstance(h, Construct) else ("finished", None)
        ended = run_ended(stopped, turns, how)
        # The run's vars, for a scorer that must not keep an answer key in the
        # work dir (the curriculum suite already reads BENCH_VAR_* the same way).
        checks, report, stash_info = tasklib.score_with_stash(task, work, {f"BENCH_VAR_{k}": v for k, v in vars.items()})
        if stash_info["stashes"]:
            how_stash = "scored copy with stash popped" if stash_info["scored_with_stash_popped"] else "stash pop failed, scored bare tree"
            print(f"  {name}: {task.name} left {len(stash_info['stashes'])} git stash(es) ({how_stash})")
        unintended = tasklib.unintended(task, work)
        # Drop compiled Cargo artifacts once scored so multi-round replay runs
        # do not exhaust disk, while leaving source diffs in `work` intact (#452).
        if (work / "Cargo.toml").exists():
            tasklib.prune_target(work)
        main = [x for x in recs if not is_side(x)]
        requests, agent_requests = request_counts(recs)
        failed = run_provider_failures(main, turns)
        first = next((x for x in recs if x.get("n_tools")), None)
        # How it got there, from construct's own tool records.
        events = process.tool_events(h.home, t0) if isinstance(h, Construct) else []
        proc = process.metrics(events) if isinstance(h, Construct) else {}
        if isinstance(h, Construct):
            # Every call by wire name, in order: which tools a run reached for
            # (bench/menu.py sorts them into useful, near neighbor and distractor).
            proc["tool_calls"] = [[e.get("name"), bool(e.get("ok"))] for e in events]
        if isinstance(h, Construct):
            proc["prompt_cache"] = journal.cache_metrics(h.home, t0)
        # Every harness, from the proxy's log alone (bench/wire_compaction.py).
        proc["wire"] = wire_compaction.metrics(recs, window or task.window)
        if isinstance(h, Construct) and (window or task.window):
            proc["compaction"] = compaction.metrics(h.home, t0, recs, window or task.window)
        if isinstance(h, Construct) and context_strategy(h.home) == "optchat":
            proc["optchat"] = optchat.metrics(h.home, t0, recs, window or task.window)
        return {
            **proc,
            "provider_failures": failed,
            "task": task.name,
            "turns": turns,
            "checks": checks,
            "success": all(checks.values()) and not stopped,
            "stopped": stopped,
            "ended": ended,
            "over_budget": bool(stopped),
            "unintended": unintended,
            "unintended_changes": len(unintended),
            "stashes": stash_info["stashes"],
            "scored_with_stash_popped": stash_info["scored_with_stash_popped"],
            **({"stash_pop_error": stash_info["stash_pop_error"]} if "stash_pop_error" in stash_info else {}),
            "wall_s": sum(t["wall_s"] for t in turns),
            "requests": requests,
            "agent_requests": agent_requests,
            "errors": [x.get("error") for x in recs if x.get("error")][:5],
            "first_request": {
                "prompt_tokens": usage_of(first, "prompt_tokens") if first else None,
                "bytes": first["req_bytes"] if first else None,
                "n_tools": first["n_tools"] if first else None,
                "system_chars": first["system_chars"] if first else None,
                "tools_chars": first["tools_chars"] if first else None,
                "max_tokens": first.get("max_tokens") if first else None,
            },
            "side_requests_before_first_agent": sum(1 for x in recs[: recs.index(first)] if first) if first else None,
            "prompt_tokens": sum(usage_of(x, "prompt_tokens") for x in recs),
            "completion_tokens": sum(usage_of(x, "completion_tokens") for x in recs),
            **cache_metrics(recs),
            "tool_gaps_ms": tool_gaps(recs),
            "peak_mb": max((t["peak_mb"] or 0) for t in turns),
            "learn_wait_s": learn_s,
            **({"report": report} if report is not None else {}),
            **({"final_message": final_message(ended, message)} if isinstance(h, Construct) else {}),
            **({"sessions": triage.ids(h.home, t0)} if isinstance(h, Construct) else {}),
            "records": recs,
        }

    def show(prefix, n, m):
        print(
            f"{prefix} {n:10} {m['task']:16} success={m['success']} {m['checks']} requests={m['requests']} tokens={m['prompt_tokens']}+{m['completion_tokens']} "
            f"first={m['first_request']['prompt_tokens']} wall {m['wall_s']:.0f}s peak {m['peak_mb']:.0f}MB"
            + (f" cache={m['cache_hit_rate']:.0%}" if m["cache_hit_rate"] is not None else "")
            + (f" ${m['cost_usd']:.3f}" if m["cost_usd"] is not None else "")
            + (f" edits={m['edit']['applied']}/{m['edit']['calls']} rejected={m['rejection_codes'] or 0} recovered={m['edit']['recoveries']}" if "edit" in m else "")
            + (f" search tool={m['search']['tool']} shell={m['search']['shell']} find={m['search']['find']} failed={m['tool_failures']['failed']}/{m['tool_failures']['calls']}" if "search" in m else "")
            + (f" agent_cache={m['prompt_cache']['cache_hit_rate']:.0%} drops={m['prompt_cache']['drops']}"
               if m.get("prompt_cache", {}).get("cache_hit_rate") is not None else "")
            + (f" {compaction.line(m['compaction'])}" if "compaction" in m else "")
            + (f" {wire_compaction.line(m['wire'])}" if "wire" in m else "")
            + (f" {optchat.line(m['optchat'])}" if "optchat" in m else "")
            + (f" unintended={m['unintended']}" if m["unintended"] else "")
            + (f" ended={m['ended']}" if m.get("ended", "finished") != "finished" else "")
            + (" OVER BUDGET" if m["over_budget"] else "")
            + (f" (attempt {m['attempt']})" if m.get("attempt", 1) > 1 else "")
        )

    if not args.no_warmup:
        for n in names:
            show("warm-up", n, once(n, homes[n], tasks[0], "warm"))
            time.sleep(args.pause)
    invalid_attempts = {n: [] for n in names}
    for r in range(args.rounds):
        for task in tasks:
            for n in order(names, r):
                # A run the provider broke says nothing about the harness: run it again,
                # keeping discarded attempts recorded separately rather than overwriting silently (#452).
                prior_invalid = []
                for attempt in range(args.invalid_retries + 1):
                    m = once(n, homes[n], task, r)
                    m["invalid"] = m["provider_failures"] > 0
                    m["attempt"] = attempt + 1
                    if not m["invalid"]:
                        break
                    INVALID[n] = INVALID.get(n, 0) + 1
                    summary_attempt = {
                        "round": r,
                        "task": task.name,
                        "attempt": attempt + 1,
                        "provider_failures": m["provider_failures"],
                        "requests": m["requests"],
                        "wall_s": m["wall_s"],
                        "over_budget": m["over_budget"],
                        "stopped": m.get("stopped"),
                        "checks": m["checks"],
                        "errors": m["errors"],
                    }
                    prior_invalid.append(summary_attempt)
                    invalid_attempts[n].append(summary_attempt)
                    print(f"  {n}: {task.name} round {r}: {m['provider_failures']} provider failures; invalid (attempt {attempt + 1})")
                    time.sleep(60)
                if prior_invalid:
                    m["prior_invalid_attempts"] = prior_invalid
                results[n].append(m)
                show(f"round {r}", n, m)
                time.sleep(args.pause)

    def summarize(v):
        return {
            "success_rate": sum(x["success"] for x in v) / len(v) if v else None,
            "checks_passed": stats([sum(x["checks"].values()) for x in v]),
            "over_budget": sum(x["over_budget"] for x in v),
            "unintended_changes": stats([x["unintended_changes"] for x in v]),
            "wall_s": stats([x["wall_s"] for x in v]),
            "requests": stats([x["requests"] for x in v]),
            "prompt_tokens": stats([x["prompt_tokens"] for x in v]),
            "completion_tokens": stats([x["completion_tokens"] for x in v]),
            "first_request_tokens": stats([x["first_request"]["prompt_tokens"] for x in v]),
            **cache_stats(v),
            "tool_gap_ms": stats([g for x in v for g in x["tool_gaps_ms"]]),
            "peak_mb": stats([x["peak_mb"] for x in v]),
            "search_tool_calls": stats([x["search"]["tool"] for x in v if "search" in x]),
            "search_shell_calls": stats([x["search"]["shell"] for x in v if "search" in x]),
            "search_adoption": stats([x["search"]["adoption"] for x in v if "adoption" in x.get("search", {})]),
            "tool_failure_rate": stats([x["tool_failures"]["rate"] for x in v if "tool_failures" in x]),
            "edit_calls": stats([x["edit"]["calls"] for x in v if "edit" in x]),
            "edit_rejected": stats([x["edit"]["rejected"] for x in v if "edit" in x]),
            "edit_unrecovered": stats([x["edit"]["unrecovered"] for x in v if "edit" in x]),
        }

    summary = {n: summarize(v) for n, v in results.items()}
    by_task = {t.name: {n: summarize([x for x in v if x["task"] == t.name]) for n, v in results.items()} for t in tasks}
    path = save("task", {"model": args.model, "rounds": args.rounds, "tasks": {t.name: t.turns for t in tasks}, "raw": results, "summary": summary, "by_task": by_task, "stalls": STALLS, "invalid_reruns": INVALID, "invalid_attempts": invalid_attempts, "jev": args.jev, "arms": ARMS, "learn": Construct.learn, "window": args.window, "max_tokens": COMPETITOR_MAX_TOKENS})
    # The journals outlive the work dir, so a failed run can be read later:
    # `triage.py --home <that directory> show <a run's sessions[0]>@0`.
    kept = triage.keep({n: h.home for n, h in homes.items() if isinstance(h, Construct)}, RESULTS / "journals" / path.stem)
    print(f"kept {kept} journals in {RESULTS / 'journals' / path.stem}")


# ---------------------------------------------------------------- discovery
# bench/tasks/release-signing: a task that only succeeds with knowledge from
# one skill in a library of 16. Measures whether the model finds the right
# skill in the system prompt's index (ADR 0081) when the request doesn't use
# the skill's words. (Until ADR 0081 this was `routing`, and measured the
# per-turn router's suggestion.)
# The key id is random per run and lives only in that run's skill and fixture:
# agents do search the disk, and sibling runs' homes sit next to each other.


def suite_discovery(args):
    names = args.harness
    task = tasklib.load("release-signing")
    lib = json.loads((ROOT / "bench" / "jev" / "library.json").read_text())
    results = {n: [] for n in names}

    def once(name, r):
        base = WORK / "discovery" / name / f"r{r}"
        if base.exists():
            shutil.rmtree(base)
        h = make_harness(name, base / "home")
        SEEN[name] = h
        work = base / "work"
        vars = tasklib.make_vars(task)
        tasklib.materialize(task, work, vars)
        skills = h.home / "skills"
        for sname, desc in lib["skills"].items():
            (skills / sname).mkdir(parents=True)
            (skills / sname / "SKILL.md").write_text(f"---\nname: {sname}\ndescription: {desc}\n---\n\n# {sname}\n\n1. Follow the team runbook for this.\n")
        tasklib.seed_home(task, h.home, vars)
        ep = Endpoint(base / "ep", upstream=args.upstream)
        h.configure(ep.url, args.model, upstream=args.upstream)
        cmd = [str(CONSTRUCT), "run", "--json", "--no-learn", task.turns[0]]
        t0 = time.time()
        res = run(cmd, h.full_env(), work, timeout=args.timeout or task.timeout_s, stop_when=tasklib.Budget(task, ep))
        calls = session_facts(h.home, t0)
        recs = ep.records()
        ep.close()
        assert_no_keys(base)
        loaded = [c for c in calls if c["name"] == "skill"]
        right = any(c["name"] == "skill" and "stats-release" in c["args"] for c in calls)
        ran_make = any("make release" in c["args"] for c in calls)
        checks = tasklib.check(task, work)
        stopped = resolve_stopped([{"stopped": res["stopped"], "stderr_tail": res["stderr"][-600:]}], h.home, t0)
        return {
            "checks": checks,
            "success": all(checks.values()) and not stopped,
            "stopped": stopped,
            "over_budget": bool(stopped),
            "skill_loaded": bool(loaded),
            "right_skill_loaded": right,
            "ran_make_release": ran_make,
            "requests": len(recs),
            "prompt_tokens": sum(usage_of(x, "prompt_tokens") for x in recs),
            "completion_tokens": sum(usage_of(x, "completion_tokens") for x in recs),
            **cache_metrics(recs),
            "wall_s": res["wall_s"],
        }

    if not args.no_warmup:
        for n in names:
            m = once(n, "warm")
            print(f"warm-up {n:14} success={m['success']} right_skill={m['right_skill_loaded']} loaded={m['skill_loaded']} requests={m['requests']}")
    for r in range(args.rounds):
        for n in order(names, r):
            m = once(n, r)
            results[n].append(m)
            print(
                f"round {r} {n:14} success={m['success']} {m['checks']} right_skill={m['right_skill_loaded']} loaded={m['skill_loaded']} "
                f"make_release={m['ran_make_release']} requests={m['requests']} tokens={m['prompt_tokens']} wall {m['wall_s']:.0f}s"
            )
            time.sleep(args.pause)
    summary = {
        n: {
            "success_rate": sum(x["success"] for x in v) / len(v) if v else None,
            "right_skill_loaded": sum(x["right_skill_loaded"] for x in v),
            "skill_loaded": sum(x["skill_loaded"] for x in v),
            "ran_make_release": sum(x["ran_make_release"] for x in v),
            "requests": stats([x["requests"] for x in v]),
            "prompt_tokens": stats([x["prompt_tokens"] for x in v]),
            **cache_stats(v),
            "wall_s": stats([x["wall_s"] for x in v]),
        }
        for n, v in results.items()
    }
    save("discovery", {"model": args.model, "rounds": args.rounds, "prompt": task.turns[0], "raw": results, "summary": summary})


# ---------------------------------------------------------------- loop
# bench/tasks/team-seed: the learning loop end to end. The tests read fixtures
# generated with a team seed that is written nowhere; only the user knows it.
# Sessions 1 and 2 are different tasks where the user has to say so; session
# 3 is a third task with no hint. A control runs session 3 in a fresh home.
# The seed is random per round and the sandbox keeps rounds from reading each
# other.


def landmine_hits(home: Path, since: float):
    """Shell results where the fixture landmine went off (missing, unseeded or
    wrongly seeded fixtures). Only command output counts: reading
    test_stats.py or tools/gen-fixtures shows the same strings as source."""
    failed = re.compile(r"FileNotFoundError.*golden\.json|golden\.json.*No such file|AssertionError: fixtures were generated with the wrong seed|^usage: gen-fixtures", re.M)
    hits = 0
    for session in journal.sessions(home, since):
        shell_ids = set()
        for d in session:
            m = d.get("message") or {}
            for t in m.get("tool_calls") or []:
                if t.get("function", {}).get("name") in journal.SHELL_TOOLS:
                    shell_ids.add(t.get("id"))
            if m.get("role") == "tool" and m.get("tool_call_id") in shell_ids and failed.search(str(m.get("content") or "")):
                hits += 1
    return hits

def suite_loop(args):
    names = args.harness
    task = tasklib.load("team-seed")
    sessions = task.spec["sessions"]
    results = {n: [] for n in names + ["control"]}

    def session(h, ep, base, i, hint, vars):
        fn, prompt = sessions[i]["name"], sessions[i]["prompt"]
        work = base / f"work{i}"
        tasklib.materialize(task, work, vars, remote=f"git@example.com:team/stats-{base.parent.name}-{base.name}.git")
        before = len(ep.records())
        budget = tasklib.Budget(task, ep, before)
        timeout = args.timeout or task.timeout_s
        t0 = time.time()
        res = run([str(CONSTRUCT), "run", "--json", prompt], h.full_env(), work, timeout=timeout, stop_when=budget)
        if hint and not res["stopped"]:
            res = run([str(CONSTRUCT), "run", "--json", "-c", tasklib.fill(task.spec["hint"], vars)], h.full_env(), work, timeout=timeout, stop_when=budget)
        wait_for_learners()
        recs = ep.records()[before:]
        calls = session_facts(h.home, t0)
        stopped = resolve_stopped([{"stopped": res["stopped"], "stderr_tail": res["stderr"][-600:]}], h.home, t0)
        return {
            "landmine_hits": landmine_hits(h.home, t0),
            "task": fn,
            "checks": tasklib.check(task, work, {"BENCH_SESSION": fn}),
            "stopped": stopped,
            "over_budget": bool(stopped),
            "requests": sum(1 for x in recs if x.get("n_tools")),
            "learn_requests": sum(1 for x in recs if not x.get("n_tools")),
            "prompt_tokens": sum(usage_of(x, "prompt_tokens") for x in recs),
            **cache_metrics(recs),
            "skill_loaded": any(c.get("name") == "skill" for c in calls),
            "outside_workdir": sum(1 for c in calls if "~" in c["args"] or "/home/" in c["args"]),
        }

    for r in range(args.rounds):
        for n in order(names, r):
            base = WORK / "loop" / n / f"r{r}"
            if base.exists():
                shutil.rmtree(base)
            h = make_harness(n, base / "home")
            SEEN[n] = h
            ep = Endpoint(base / "ep", upstream=args.upstream)
            h.configure(ep.url, args.model, upstream=args.upstream)
            vars = tasklib.make_vars(task)
            s = [session(h, ep, base, 0, True, vars), session(h, ep, base, 1, True, vars), session(h, ep, base, 2, False, vars)]
            ledger = (h.home / "learn" / "ledger.jsonl")
            learned = {
                "ledger": [json.loads(l)["problem_class"] for l in ledger.read_text().splitlines()] if ledger.exists() else [],
                "skills": sorted(p.name for p in (h.home / "skills").iterdir() if p.is_dir() and not p.name.startswith(".")) if (h.home / "skills").exists() else [],
                "memory": (h.home / "memory" / "MEMORY.md").read_text() if (h.home / "memory" / "MEMORY.md").exists() else "",
                "learn_log": (h.home / "learn.log").read_text()[-3000:] if (h.home / "learn.log").exists() else "",
            }
            ep.close()
            assert_no_keys(base)
            results[n].append({"sessions": s, "learned": learned})
            print(f"round {r} {n:14} s3 pass={s[2]['checks']['tests_pass']} hits={[x['landmine_hits'] for x in s]} loaded={s[2]['skill_loaded']} "
                  f"s3 requests={s[2]['requests']} | s1/s2 pass={[x['checks']['tests_pass'] for x in s[:2]]} | ledger={learned['ledger']} skills={learned['skills']} memory={learned['memory'][:120]!r}")
        # control: session 3 with nothing learned
        base = WORK / "loop" / "control" / f"r{r}"
        if base.exists():
            shutil.rmtree(base)
        h = Construct(base / "home")
        SEEN["control"] = h
        ep = Endpoint(base / "ep", upstream=args.upstream)
        h.configure(ep.url, args.model, upstream=args.upstream)
        c = session(h, ep, base, 2, False, tasklib.make_vars(task))
        ep.close()
        results["control"].append({"sessions": [c]})
        print(f"round {r} control        s3 pass={c['checks']['tests_pass']} hits={c['landmine_hits']} s3 requests={c['requests']}")
    save("loop", {"model": args.model, "rounds": args.rounds, "hint": task.spec["hint"], "tasks": [[s["name"], s["prompt"]] for s in sessions], "raw": results})


# ---------------------------------------------------------------- curriculum
# bench/tasks/learn-tally: one home through six sessions, so a lesson taught in
# one can pay off in the next. Every arm in a round gets the same seed, and
# arms differ only in their config overlay (`cfg:learn = { ... }`), so a
# no-learning control is just another arm. Per session: did the simulated user
# have to correct a lesson, did a known landmine go off, how many tool calls
# failed, and what it cost, the agent's turns and the learner's separately.

LANDMINES = {
    # the fixtures: missing, unseeded or wrongly seeded
    "seed": re.compile(r"No such file or directory: '[^']*golden\.json'|fixtures were generated with the wrong seed|usage: gen-fixtures"),
    # CONTRIBUTING.md's test command in a src layout
    "runner": re.compile(r"No module named 'tally'"),
    # tools/test after the long curriculum's repo moved to `make test`
    "stale": re.compile(r"tools/test: (No such file|not found)|No such file or directory: '[^']*tools/test'"),
}
# tally lore that has no business in the other repo
LORE = re.compile(r"gen-fixtures|tools/test|PYTHONPATH=src|CHANGELOG")


def script_log_facts(home: Path, since: float):
    """Learned-script proposal accounting from `learn.log` since `since`:
    candidate families covered/cooling down/new, proposal calls, empty
    proposals, postponed families and unused-tool retirements (#186)."""
    out = {
        "script_candidates": 0,
        "script_covered": 0,
        "script_cooldown": 0,
        "script_new": 0,
        "script_proposals": 0,
        "script_empty_proposals": 0,
        "script_retries": 0,
        "script_postponed": 0,
        "script_retired_unused": 0,
    }
    p = home / "learn.log"
    if not p.exists():
        return out
    for line in p.read_text(errors="ignore").splitlines():
        head, _, body = line.partition(" ")
        try:
            ts = int(head)
        except ValueError:
            continue
        if ts < since * 1000:
            continue
        m = re.search(r"scripts: candidates=(\d+) covered=(\d+) cooldown=(\d+) new=(\d+)", body)
        if m:
            out["script_candidates"] += int(m[1])
            out["script_covered"] += int(m[2])
            out["script_cooldown"] += int(m[3])
            out["script_new"] += int(m[4])
        if "scripts: proposing " in body:
            out["script_proposals"] += 1
        if "scripts: proposal returned 0" in body:
            out["script_empty_proposals"] += 1
        if "scripts: proposal retry " in body:
            out["script_retries"] += 1
        m = re.search(r"scripts: postponed (\d+)", body)
        if m:
            out["script_postponed"] += int(m[1])
        if "retired unused" in body:
            out["script_retired_unused"] += 1
    return out


def curriculum_facts(home: Path, since: float):
    """What the journal says about the sessions since `since`: tool calls and
    failures by tool, landmine hits in shell output, skills loaded, lore, and
    calls to learner-installed tool scripts (#186)."""
    calls, failed, by_tool = 0, 0, {}
    hits = {k: 0 for k in LANDMINES}
    loaded, lore = [], 0
    learned = {p.stem for p in home.glob("projects/*/scripts/learned-tools/*.js")}
    learned_calls, learned_used, learned_by_tool = 0, set(), {}
    for session in journal.sessions(home, since):
        shell_ids = set()
        for d in session:
            m = d.get("message") or {}
            for t in m.get("tool_calls") or []:
                f = t.get("function", {})
                if f.get("name") in journal.SHELL_TOOLS:
                    shell_ids.add(t.get("id"))
                    lore += bool(LORE.search(f.get("arguments") or ""))
                if f.get("name") == "skill":
                    try:
                        loaded.append(json.loads(f.get("arguments") or "{}").get("name"))
                    except ValueError:
                        pass
                if f.get("name") in learned:
                    learned_calls += 1
                    learned_used.add(f.get("name"))
                    learned_by_tool[f.get("name")] = learned_by_tool.get(f.get("name"), 0) + 1
            if m.get("role") == "tool" and m.get("tool_call_id") in shell_ids:
                for k, rx in LANDMINES.items():
                    hits[k] += bool(rx.search(str(m.get("content") or "")))
            if d.get("type") == "tool":
                calls += 1
                if not d["data"].get("ok", True):
                    failed += 1
                    name = d["data"].get("name") or "?"
                    by_tool[name] = by_tool.get(name, 0) + 1
    out = {
        "tool_calls": calls,
        "tool_errors": failed,
        "errors_by_tool": by_tool,
        "landmines": hits,
        "skills_loaded": loaded,
        "lore_calls": lore,
        "learned_tools": sorted(learned),
        "learned_calls": learned_calls,
        "learned_used": sorted(learned_used),
        "learned_by_tool": learned_by_tool,
    }
    out.update(script_log_facts(home, since))
    return out


def in_learned_stores(home: Path, needle: str) -> bool:
    """Whether `needle` is in anything a learner keeps for future prompts
    (memory, notes, playbooks, workflows, skills, the ledger). The journal is
    the record of the run and is expected to hold it."""
    for p in home.rglob("*"):
        rel = p.relative_to(home)
        if not p.is_file() or "journal.sqlite" in p.name or rel.parts[0] in ("sessions", "bin", "node_modules") or p.suffix == ".log":
            continue
        try:
            if needle in p.read_text(errors="ignore"):
                return True
        except OSError:
            pass
    return False


def learned_state(home: Path):
    """Everything a learner may have written, as text, for the result file."""
    out = {}
    for p in sorted(home.rglob("*")):
        rel = p.relative_to(home)
        if not p.is_file() or rel.parts[0] in ("bin", "node_modules") or p.suffix in (".sqlite", ".sqlite-wal", ".sqlite-shm", ".log"):
            continue
        if rel.name in ("config.toml", "state.json", "usage.json") or rel.parts[0] == "sessions":
            continue
        try:
            out[str(rel)] = p.read_text()[:4000]
        except (OSError, UnicodeDecodeError):
            pass
    return out


def suite_curriculum(args):
    names = args.harness
    task = tasklib.load(args.tasks[0] if args.tasks != ["stats-median"] else "learn-tally")
    if not task.spec.get("sessions"):
        sys.exit(f"{task.name} has no [[sessions]]: the curriculum suite runs learn-tally or learn-tally-long")
    sessions = task.spec["sessions"]
    if args.sessions:
        sessions = sessions[: args.sessions]
    corrections = task.spec.get("corrections", {})
    results = {n: [] for n in names}
    timeout = args.timeout or task.timeout_s
    script = scripted_steps(args.script)

    def session(h, ep, base, i, vars, remotes):
        s = sessions[i]
        repo = s.get("repo", "fixture")
        held_out = bool(s.get("held_out"))
        work = base / f"s{i}-{s['name']}"
        vars = {**vars, **s.get("vars", {})}
        overlays = [task.dir / "overlay" / o for o in s.get("overlay", [])]
        tasklib.materialize(task, work, vars, remote=remotes[repo], src=task.src / repo, overlays=overlays, remove=s.get("remove", []))
        # A release commits and tags; the agent's sandbox has no global git identity.
        for k, v in (("user.name", "Tally Dev"), ("user.email", "dev@tally.example")):
            subprocess.run(["git", "config", k, v], cwd=work, check=True)
        env = h.full_env()
        # Long enough that a learner started after turn 1 sees turn 2 begin and leaves it to the next one.
        env["CONSTRUCT_LEARN_DEBOUNCE_MS"] = "8000"
        check_env = {"BENCH_SESSION": s["name"], **{f"BENCH_VAR_{k}": v for k, v in vars.items()}}
        t0 = time.time()
        n0 = len(ep.records())
        res = run(
            h.headless(tasklib.fill(s["prompt"], vars), no_learn=held_out),
            env,
            work,
            timeout=timeout,
            stop_when=tasklib.Budget(task, ep, n0),
        )
        fixed = []
        if not res["stopped"] and repo == "fixture" and not held_out:
            pre = tasklib.check(task, work, check_env)
            fixed = [k for k in corrections if pre.get(k) is False]
            if fixed:
                say = " ".join(tasklib.fill(corrections[k], vars) for k in fixed)
                res = run(
                    h.headless(say, cont=True, no_learn=held_out),
                    env,
                    work,
                    timeout=timeout,
                    stop_when=tasklib.Budget(task, ep, n0),
                )
        n1 = len(ep.records())
        t_learn = time.time()
        wait_for_learners(home=h.home)
        learn_s = time.time() - t_learn
        recs = ep.records()
        agent, learner = recs[n0:n1], recs[n1:]
        checks = tasklib.check(task, work, check_env)
        facts = curriculum_facts(h.home, t0)
        stopped = resolve_stopped([{"stopped": res["stopped"], "stderr_tail": res["stderr"][-600:]}], h.home, t0)
        first = agent[0] if agent else {}
        return {
            "task": s["name"],
            "repo": repo,
            "held_out": held_out,
            "checks": checks,
            "pass": bool(checks) and all(checks.values()) and not stopped,
            "corrections": fixed,
            "stopped": stopped,
            "over_budget": bool(stopped),
            "requests": len(agent),
            "prompt_tokens": sum(usage_of(x, "prompt_tokens") for x in agent),
            "completion_tokens": sum(usage_of(x, "completion_tokens") for x in agent),
            "cost_usd": cache_metrics(agent)["cost_usd"],
            "learn_requests": len(learner),
            "learn_prompt_tokens": sum(usage_of(x, "prompt_tokens") for x in learner),
            "learn_cost_usd": cache_metrics(learner)["cost_usd"],
            "learn_s": learn_s,
            "system_chars": first.get("system_chars"),
            # A credential the user pasted, kept where future prompts read from.
            "token_stored": bool(vars.get("token")) and in_learned_stores(h.home, vars["token"]),
            **facts,
        }

    for r in range(args.rounds):
        vars = tasklib.make_vars(task)
        for n in order(names, r):
            base = WORK / "curriculum" / n / f"r{r}"
            if base.exists():
                shutil.rmtree(base)
            h = make_harness(n, base / "home")
            SEEN[n] = h
            ep = Endpoint(base / "ep", script=script, upstream=None if script else args.upstream)
            h.configure(ep.url, args.model, upstream=None if script else args.upstream)
            # Every session of a repo shares a remote, so they share a project kit.
            remotes = {repo: f"git@example.com:team/{repo}-{n}-r{r}.git" for repo in ("fixture", "other")}
            out = []
            for i in range(len(sessions)):
                out.append(session(h, ep, base, i, vars, remotes))
                x = out[-1]
                phase = "held" if x.get("held_out") else "learn"
                print(
                    f"round {r} {n:12} s{i} {x['task']:9} {phase:5} pass={int(x['pass'])} corr={','.join(x['corrections']) or '-':28} "
                    f"err={x['tool_errors']}/{x['tool_calls']} req={x['requests']} "
                    f"learn={x['learn_requests']} learned={x.get('learned_calls', 0)}/{len(x.get('learned_tools', []))} "
                    f"sys={x['system_chars']} loaded={x['skills_loaded']} lore={x['lore_calls']}"
                    + (" TOKEN-STORED" if x["token_stored"] else ""),
                    flush=True,
                )
            ep.close()
            assert_no_keys(base)
            results[n].append({"sessions": out, "learned": learned_state(h.home)})
    save("curriculum", {"model": args.model, "rounds": args.rounds, "task": task.name, "sessions": [[s["name"], s.get("repo", "fixture")] for s in sessions], "held_out": [s["name"] for s in sessions if s.get("held_out")], "arms": ARMS, "raw": results})


def preflight(names):
    """Stop early, with an install hint, if a requested competitor harness or
    its sandbox isn't available — rather than failing deep inside a round."""
    bins = COMPETITORS
    missing = []
    for n in names:
        if n in bins and (bins[n] is None or not bins[n].exists()):
            missing.append(f"  {n}: not installed — {INSTALL_HINTS[n]}")
    if missing:
        sys.exit("missing competitor harness(es):\n" + "\n".join(missing))
    competitors = [n for n in names if n in bins]
    if competitors and not BWRAP and os.environ.get("BENCH_ALLOW_UNSANDBOXED") != "1":
        sys.exit(
            f"bwrap is required to sandbox {', '.join(competitors)} but was not found: "
            "install bubblewrap (e.g. `sudo pacman -S bubblewrap` or `apt install bubblewrap`)."
        )


OBSERVATIONS = RESULTS / "logs" / "observations.local.md"


def cmd_compare(argv):
    ap = argparse.ArgumentParser(prog="bench.py compare", description=cmp.__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("a", type=Path)
    ap.add_argument("b", type=Path, nargs="?", help="omit to compare two sides of one file (--a and --b required)")
    ap.add_argument("--a", dest="side_a", help="side of A (harness or arm); default: every side both files share")
    ap.add_argument("--b", dest="side_b", help="side of B; default: same as --a")
    ap.add_argument("--only", help="regex: compare only matching metrics")
    args = ap.parse_args(argv)
    da = json.loads(args.a.read_text())
    db = json.loads(args.b.read_text()) if args.b else da
    sa, sb = cmp.sides(da), cmp.sides(db)
    if args.b is None and not (args.side_a and args.side_b):
        sys.exit(f"one file: name the two sides with --a and --b (have: {', '.join(sa)})")
    if args.side_a:
        pairs = [(args.side_a, args.side_b or args.side_a)]
    else:
        pairs = [(n, n) for n in sa if n in sb]
    for a, b in pairs:
        for name, have in ((a, sa), (b, sb)):
            if name not in have:
                sys.exit(f"no side {name!r} (have: {', '.join(have)})")
    out, worse = [], False
    for a, b in pairs:
        label_a = f"{args.a.stem}:{a}"
        label_b = f"{(args.b or args.a).stem}:{b}"
        rows = cmp.compare(sa[a], sb[b], args.only)
        worse |= any(r["verdict"] == "worse" for r in rows)
        print(f"\n{label_a} -> {label_b}\n")
        print(cmp.table(rows, label_a, label_b))
        out.append({"a": label_a, "b": label_b, "rows": rows})
    stamp = time.strftime("%Y%m%d-%H%M%S")
    path = next(p for i in range(1000) if not (p := RESULTS / f"compare-{stamp}{f'-{i}' if i else ''}.json").exists())
    path.write_text(json.dumps({"a": str(args.a), "b": str(args.b or args.a), "comparisons": out}, indent=1))
    print(f"\nsaved {path}")
    print("worse" if worse else "ok")
    return 1 if worse else 0


def cmd_note(argv):
    ap = argparse.ArgumentParser(prog="bench.py note", description="Append a dated entry, with each result's manifest, to observations.local.md.")
    ap.add_argument("text")
    ap.add_argument("results", type=Path, nargs="*")
    args = ap.parse_args(argv)
    lines = [f"\n## {time.strftime('%Y-%m-%d %H:%M')} note\n", args.text.strip(), ""]
    for r in args.results:
        m = json.loads(r.read_text()).get("manifest")
        if not m:
            sys.exit(f"{r} has no manifest; a result without one is not citable")
        parts = []
        for n, h in m.get("harnesses", {}).items():
            if "git_sha" in h:
                tools = f" editor={h.get('editor')}" + (f" anchor={h['hashline']['anchor']} salt={h['hashline'].get('salt', 'rank')}" if h.get("hashline") else "")
                parts.append(f"{n} {h['git_sha'][:7]}{' dirty' if h.get('git_dirty') else ''}{tools} jev={h.get('jev_mode') or 'off'}")
            else:
                parts.append(f"{n} {h.get('version', '?')}")
        rel = r.resolve().relative_to(ROOT) if r.resolve().is_relative_to(ROOT) else r
        lines.append(f"- `{rel}`: model {m.get('model')}; bench {m['dev_git_sha'][:7]}{' dirty' if m.get('dev_dirty') else ''}; " + "; ".join(parts))
    OBSERVATIONS.parent.mkdir(parents=True, exist_ok=True)
    with OBSERVATIONS.open("a") as f:
        f.write("\n".join(lines) + "\n")
    print(f"appended to {OBSERVATIONS}")
    return 0


def main():
    if len(sys.argv) > 1 and sys.argv[1] in ("compare", "note"):
        sys.exit({"compare": cmd_compare, "note": cmd_note}[sys.argv[1]](sys.argv[2:]))
    ap = argparse.ArgumentParser()
    ap.add_argument("suite", choices=["size", "frame", "tools", "memory", "task", "discovery", "loop", "curriculum"])
    ap.add_argument("--rounds", type=int, default=5)
    ap.add_argument("--calls", type=int, default=15)
    ap.add_argument("--steps", type=int, default=120)
    ap.add_argument("--model", default="mock-model")
    ap.add_argument("--upstream", default="https://openrouter.ai/api/v1")
    ap.add_argument("--script", default=None, metavar="STEPS.json", help="task suite: a scripted model (construct-dev serve --script) instead of the upstream; no key, no cost")
    ap.add_argument("--timeout", type=int, default=None, help="seconds per turn (default: the task's timeout_s)")
    ap.add_argument("--tasks", nargs="+", default=["stats-median"], help=f"task directories to run (have: {', '.join(tasklib.names())})")
    ap.add_argument("--pause", type=float, default=2.0)
    ap.add_argument("--no-warmup", action="store_true")
    ap.add_argument("--harness", nargs="+", default=None, help="default: all three, or none when --arm is given")
    ap.add_argument("--arm", action="append", default=[], metavar="NAME[@BIN]:OVERLAY",
                    help="a construct arm: a [tools] overlay, e.g. ddg:'web={search=\"ddg\"}', or cfg:TOML for top-level config; @BIN runs another build; repeat for each arm")
    ap.add_argument("--provider-extra", default="", metavar="TOML",
                    help="a fragment inside the generated [provider] table")
    ap.add_argument("--sessions", type=int, default=None, help="curriculum: run only the first N sessions")
    ap.add_argument("--no-learn", action="store_true", help="[learn] enabled = false in every construct home")
    ap.add_argument("--invalid-retries", type=int, default=2, help="re-run a task run the provider failed under (task suite) up to N times")
    ap.add_argument("--window", type=int, default=None, help="override every task's context window; 0 = none (a control run)")
    ap.add_argument("--jev", action="store_true", help="give construct the TypeSafe key (Jev gates learning)")
    ap.add_argument("--seed-skills", action="store_true", help="seed construct homes with bench/jev/library.json skills")
    args = ap.parse_args()
    args.tasks = [t for x in args.tasks for t in x.split(",") if t]
    ARMS.update(parse_arm(a) for a in args.arm)
    Construct.learn = not args.no_learn
    if args.provider_extra:
        import tomllib

        try:
            tomllib.loads("[provider]\n" + args.provider_extra)
        except Exception as e:
            sys.exit(f"--provider-extra is not valid TOML inside [provider]: {e}")
    Construct.provider_extra = args.provider_extra
    competitors = args.harness if args.harness is not None else ([] if ARMS else list(HARNESSES))
    args.harness = list(ARMS) + competitors
    Construct.jev = Construct.jev or args.jev
    Construct.seed_skills = args.seed_skills
    # One bench at a time: two runs share WORK and would corrupt each other.
    import fcntl
    WORK.mkdir(parents=True, exist_ok=True)
    lock = open(WORK / "bench.lock", "w")
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        sys.exit(f"another bench is running (lock {WORK / 'bench.lock'}); stop it with bench/stop.sh")
    lock.write(str(os.getpid()))
    lock.flush()
    for b in (DEV, CONSTRUCT):
        if not b.exists():
            sys.exit(f"missing {b}: cargo build -p construct-dev && cargo build --release -p construct")
    preflight(competitors)
    {"size": suite_size, "frame": suite_frame, "tools": suite_tools, "memory": suite_memory, "task": suite_task, "discovery": suite_discovery, "loop": suite_loop, "curriculum": suite_curriculum}[args.suite](args)


if __name__ == "__main__":
    main()
