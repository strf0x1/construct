"""A direct online A/B of the compaction fork's cache behaviour.

Starts construct-dev's recording proxy against OpenRouter (the API key stays in
the construct keyring; the proxy resolves it with `--key-secret`), then sends
three requests with the same model and temperature:

  prime  the conversation (system + tools + messages) with no summary ask
  fork   the same bytes, plus a final user turn asking for a summary
  plain  a fresh summarizer system prompt, no tools, the transcript as text

A fork should reuse the primed prefix (cached_tokens > 0). The plain request
shares no prefix and should be 0. This measures the provider, not the agent.

    python3 bench/fork_probe.py --model anthropic/claude-haiku-5.5
    python3 bench/fork_probe.py --model deepseek/deepseek-v4.1-flash-1017

`--cache-control` adds the top-level `cache_control` construct puts on an
Anthropic-route request; it is off for models with automatic prefix caching.
"""

import argparse
import json
import os
import secrets
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEV = ROOT / "target" / "debug" / "construct-dev"


def conversation(tokens: int) -> tuple[str, list[dict]]:
    """A deterministic conversation of roughly `tokens` prompt tokens."""
    system = (
        "You are a coding agent working in the repository at /repo. Read files before editing, "
        "keep edits small, run the test suite after changes, and never invent output. "
    ) * 8
    messages = []
    i = 0
    while sum(len(m["content"]) for m in messages) < tokens * 4:
        messages.append({"role": "user", "content": f"Question {i}: explain module_{i} and what calls it. " * 12})
        messages.append(
            {
                "role": "assistant",
                "content": (
                    f"module_{i} owns the {i}-th stage: it validates input, delegates to the "
                    f"storage layer, and returns a typed result. Its callers are handler_{i} and "
                    f"worker_{i}; both rely on its invariant that stage {i} never mutates input. "
                )
                * 8,
            }
        )
        i += 1
    # Providers reject a request that ends on an assistant turn (assistant
    # prefill), and a real conversation ends on a user turn or tool result.
    messages.append({"role": "user", "content": "Continue the task from where it left off."})
    return system, messages


def tools() -> list[dict]:
    return [
        {
            "type": "function",
            "function": {
                "name": "read",
                "description": "Read a file",
                "parameters": {"type": "object", "properties": {"path": {"type": "string"}}, "required": ["path"]},
            },
        },
        {
            "type": "function",
            "function": {
                "name": "write",
                "description": "Write a file",
                "parameters": {
                    "type": "object",
                    "properties": {"path": {"type": "string"}, "content": {"type": "string"}},
                    "required": ["path", "content"],
                },
            },
        },
    ]


def body(model: str, messages: list[dict], tools_: list[dict], cache_control: bool) -> dict:
    b = {"model": model, "messages": messages, "stream": False, "max_tokens": 64}
    if tools_:
        b["tools"] = tools_
    if cache_control:
        b["cache_control"] = {"type": "ephemeral"}
    return b


def post(url: str, payload: dict) -> dict:
    data = json.dumps(payload).encode()
    req = urllib.request.Request(url + "/chat/completions", data=data, headers={"Content-Type": "application/json"})
    try:
        with urllib.request.urlopen(req, timeout=180) as r:
            return json.loads(r.read())
    except urllib.error.HTTPError as e:
        print(f"HTTP {e.code}: {e.read().decode()[:800]}", file=sys.stderr)
        raise


def cached(usage: dict) -> int:
    for key in ("prompt_cache_hit_tokens",):
        if isinstance(usage.get(key), int):
            return usage[key]
    details = usage.get("prompt_tokens_details") or {}
    return int(details.get("cached_tokens") or 0)


def mark_fork(messages: list[dict]) -> None:
    """Mark the nearest pre-instruction message that can carry a breakpoint."""
    for m in reversed(messages[:-1]):
        if m.get("role") not in ("system", "user", "assistant"):
            continue
        c = m.get("content")
        if isinstance(c, str):
            m["content"] = [{"type": "text", "text": c, "cache_control": {"type": "ephemeral"}}]
            return
        if isinstance(c, list) and c:
            c[-1]["cache_control"] = {"type": "ephemeral"}
            return


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--model", required=True)
    ap.add_argument("--tokens", type=int, default=6000, help="approximate prompt tokens in the conversation")
    ap.add_argument("--key-secret", default="OPENROUTER_API_KEY")
    ap.add_argument("--key-env", default=None, help="read upstream key from this environment variable instead of secretspec")
    ap.add_argument("--key-file", default=None, help="read upstream key from this chmod-600 file instead of secretspec")
    ap.add_argument("--no-auth", action="store_true", help="start the proxy with no upstream key (a local router)")
    ap.add_argument("--dummy-auth", action="store_true", help="send Bearer local for localhost servers that require an Authorization header")
    ap.add_argument("--upstream", default="https://openrouter.ai/api/v1")
    ap.add_argument("--cache-control", action="store_true", help="top-level cache_control (Anthropic route)")
    ap.add_argument("--breakpoint-content", action="store_true", help="cache_control on the last conversation message (Anthropic canonical)")
    ap.add_argument("--prime-top", action="store_true", help="prime with a top-level cache_control, fork with a content breakpoint (the real mixed case)")
    ap.add_argument("--fork-max-tokens", type=int, default=None, help="give the fork a different max_tokens from the prime (test the cache key)")
    ap.add_argument("--end-tool", action="store_true", help="end the conversation on a tool result, as a real cut usually does")
    ap.add_argument("--mark-tool", action="store_true", help="with --prime-top: mark the tool result itself, not an earlier message")
    ap.add_argument("--fork-effort", default=None, help="add reasoning_effort to the fork body only (test the cache key)")
    ap.add_argument("--fork-temperature", type=float, default=None, help="add temperature to the fork body only")
    ap.add_argument("--fork-tool-choice", default=None, help="set tool_choice on the fork only (e.g. none)")
    ap.add_argument("--fork-no-think", action="store_true", help="set chat_template_kwargs.enable_thinking=false on the fork only (local servers)")
    ap.add_argument("--fork-prompt", default=None, help="override the fork instruction (to tempt a tool call)")
    ap.add_argument("--provider-only", default=None, help="OpenRouter provider slug(s), comma-separated, pinned for all three requests")
    args = ap.parse_args()

    if not DEV.exists():
        sys.exit(f"missing {DEV}: cargo build -p construct-dev")
    with tempfile.TemporaryDirectory(prefix="fork-probe-") as tmp:
        tmp = Path(tmp)
        port_file, log = tmp / "port", tmp / "log.jsonl"
        proxy_args = [str(DEV), "serve", "--upstream", args.upstream, "--port-file", str(port_file), "--log", str(log)]
        proxy_env = dict(os.environ)
        if args.dummy_auth:
            proxy_args += ["--key-env", "BENCH_UPSTREAM_TOKEN"]
            proxy_env["BENCH_UPSTREAM_TOKEN"] = "local"
        elif args.key_env:
            proxy_args += ["--key-env", args.key_env]
        elif args.key_file:
            import provider as bench_provider
            proxy_args += ["--key-env", "BENCH_UPSTREAM_TOKEN"]
            proxy_env["BENCH_UPSTREAM_TOKEN"] = bench_provider.read_key(Path(args.key_file))
        elif not args.no_auth:
            proxy_args += ["--key-secret", args.key_secret]
            proxy_env.setdefault("SECRETSPEC_REASON", f"Run requested compaction fork probe for {args.model}")
        proc = subprocess.Popen(
            proxy_args,
            env=proxy_env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
        )
        try:
            for _ in range(1500):
                if port_file.exists() and port_file.read_text().strip():
                    break
                if proc.poll() is not None:
                    sys.exit("proxy failed: " + proc.stderr.read().decode()[-800:])
                time.sleep(0.02)
            else:
                proc.terminate()
                sys.exit("proxy did not become ready within 30s (waiting on secretspec approval?): " + proc.stderr.read().decode()[-800:])
            url = f"http://127.0.0.1:{int(port_file.read_text())}/v1"

            system, messages = conversation(args.tokens)
            # A fresh nonce makes this run's prompt cold, so `prime` is a real
            # first request even though earlier probe runs used the same text.
            nonce = secrets.token_hex(8)
            system = f"[probe {nonce}] {system}"
            messages[0]["content"] = f"[probe {nonce}] {messages[0]['content']}"
            if args.end_tool:
                messages.pop()  # drop the final "Continue" user turn
                messages.append(
                    {
                        "role": "assistant",
                        "content": None,
                        "tool_calls": [
                            {
                                "id": "call_1",
                                "type": "function",
                                "function": {"name": "read", "arguments": "{\"path\":\"module_0.py\"}"},
                            }
                        ],
                    }
                )
                messages.append({"role": "tool", "tool_call_id": "call_1", "content": "module_0.py: " + "a" * 1500})
            tools_ = tools()
            transcript = "\n\n".join(f"{m['role'].upper()}: {m['content']}" for m in messages)
            if args.breakpoint_content:
                messages[-1]["content"] = [
                    {"type": "text", "text": messages[-1]["content"], "cache_control": {"type": "ephemeral"}}
                ]
            prime = body(
                args.model,
                [{"role": "system", "content": system}, *messages],
                tools_,
                (args.cache_control and not args.breakpoint_content) or args.prime_top,
            )
            fork = json.loads(json.dumps(prime))
            fork["messages"].append(
                {
                    "role": "user",
                    "content": args.fork_prompt
                    or (
                        "Summarize the conversation above; it is being compacted to fit the context window. "
                        "Write dense Markdown with Goal, Progress, Facts, Open and Next."
                    ),
                }
            )
            if args.prime_top:
                # Normal turns carry the top-level breakpoint; the fork must put
                # the breakpoint on the nearest pre-instruction message that can
                # carry one (a tool result cannot).
                fork.pop("cache_control", None)
                if args.mark_tool:
                    prev = fork["messages"][-2]
                    prev["content"] = [{"type": "text", "text": prev["content"], "cache_control": {"type": "ephemeral"}}]
                else:
                    mark_fork(fork["messages"])
            if args.fork_max_tokens is not None:
                fork["max_tokens"] = args.fork_max_tokens
            if args.fork_effort is not None:
                fork["reasoning_effort"] = args.fork_effort
            if args.fork_temperature is not None:
                fork["temperature"] = args.fork_temperature
            if args.fork_tool_choice is not None:
                fork["tool_choice"] = args.fork_tool_choice
            if args.fork_no_think:
                fork["chat_template_kwargs"] = {"enable_thinking": False}
            plain = body(
                args.model,
                [
                    {
                        "role": "system",
                        "content": (
                            f"[probe {nonce}] You compact an agent's working context. The agent continues from your summary "
                            "alone. Write dense Markdown with Goal, Progress, Facts, Open and Next."
                        ),
                    },
                    {"role": "user", "content": transcript},
                ],
                [],
                args.cache_control and not args.breakpoint_content,
            )

            results = []
            only = [p.strip() for p in args.provider_only.split(",")] if args.provider_only else None
            for name, payload in (("prime", prime), ("fork", fork), ("plain", plain)):
                if only:
                    payload["provider"] = {"only": only, "allow_fallbacks": False}
                started = time.perf_counter()
                r = post(url, payload)
                elapsed = (time.perf_counter() - started) * 1000
                u = r.get("usage") or {}
                choice = (r.get("choices") or [{}])[0]
                msg = choice.get("message") or {}
                calls = len(msg.get("tool_calls") or [])
                finish = choice.get("finish_reason") or ""
                results.append((name, int(u.get("prompt_tokens") or 0), cached(u), r.get("provider"), u, elapsed, finish, calls))
                time.sleep(0.5)

            print(f"model: {args.model}  upstream: {args.upstream}\n")
            print(f"{'request':<8} {'provider':<20} {'prompt':>8} {'cached':>8} {'write':>7} {'share':>7} {'wall_ms':>8} {'finish':<12} {'calls':>5}")
            for name, prompt, hit, provider, u, elapsed, finish, calls in results:
                share = f"{hit / prompt * 100:.1f}%" if prompt else "-"
                details = u.get("prompt_tokens_details") or {}
                write = int(details.get("cache_write_tokens") or u.get("cache_write_tokens") or 0)
                prov = (provider if isinstance(provider, str) else (provider or {}).get("name", ""))[:20]
                print(f"{name:<8} {prov:<20} {prompt:>8,} {hit:>8,} {write:>7,} {share:>7} {elapsed:>8.0f} {finish:<12} {calls:>5}")
            by = dict((n, (p, c)) for n, p, c, _, _, _, _, _ in results)
            f_prompt, f_hit = by["fork"]
            _, p_hit = by["plain"]
            print()
            print(f"fork reused {f_hit:,} of {f_prompt:,} prompt tokens" + (" ✓" if f_hit > 0 else " ✗ (no hit)"))
            print(f"plain reused {p_hit:,} (expected 0)" + ("" if p_hit == 0 else " — unexpected"))
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()


if __name__ == "__main__":
    main()
