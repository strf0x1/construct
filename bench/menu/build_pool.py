"""Build bench/menu/pool.json, the distractor tools for the menu-size bench
(#438), from the MCP-Zero "MCP-tools" dataset (MIT, github.com/xfey/MCP-Zero):
real MCP servers' tool names and descriptions, so a distractor reads like
something a user installed rather than something a model wrote.

    python3 -I bench/menu/build_pool.py ~/Downloads/mcp_tools_with_embedding.json

The dataset flattens each parameter to "(type) description"; this turns that
back into a JSON schema. Servers are picked by name (dev tooling first, then
the general ones people install beside it), at most CAP tools each, and
written without the embeddings. Rebuilding from the same file is
byte-identical, so pool.json is reviewable in a diff.
"""

import json
import re
import sys
from pathlib import Path

# Dataset server name -> wire name. Order is irrelevant: menu.py shuffles
# servers with a seed. A wire name must survive inside `mcp__<server>__<tool>`.
SERVERS = {
    "GitHub": "github", "GitLab": "gitlab", "Atlassian": "atlassian", "Linear (Go)": "linear",
    "Sentry": "sentry", "CircleCI": "circleci", "Github Actions": "github-actions", "Heroku": "heroku",
    "Raygun": "raygun", "Datadog": "datadog", "Grafana": "grafana", "Docker": "docker",
    "Kubernetes and OpenShift": "kubernetes", "PostgreSQL": "postgres", "Sqlite": "sqlite",
    "Redis Cloud API": "redis-cloud", "MongoDB Lens": "mongodb", "Neon": "neon", "Slack": "slack",
    "Git": "git", "Filesystem": "filesystem", "Puppeteer": "puppeteer", "Memory": "memory-graph",
    "Time": "time", "Sequential Thinking": "sequential-thinking", "Brave Search": "brave-search",
    "Stripe": "stripe", "Firebase": "firebase", "Prometheus": "prometheus", "Codacy": "codacy",
    "Semgrep": "semgrep", "Bitrise": "bitrise", "Airflow": "airflow", "Azure DevOps": "azure-devops",
    "ServiceNow": "servicenow", "ClickUp": "clickup", "Todoist": "todoist", "Google Calendar": "gcal",
    "Gmail": "gmail", "consul-mcp": "consul", "Okta": "okta", "Kong Konnect": "konnect",
    "Lightdash": "lightdash", "Snowflake": "snowflake", "Contentful-mcp": "contentful",
    "Monday.com": "monday", "Productboard": "productboard", "Outline": "outline",
    "OpenAPI Schema": "openapi-schema", "Elasticsearch": "elasticsearch", "Terminal-Control": "terminal",
    "Meilisearch": "meilisearch", "Unstructured": "unstructured", "Tinybird": "tinybird",
}
CAP = 24
TYPES = {"string", "number", "integer", "boolean", "array", "object"}


def schema(params) -> dict:
    props, required = {}, []
    for name, text in (params or {}).items():
        text = str(text)
        m = re.match(r"\s*\(([^)]*)\)\s*(.*)", text, re.S)
        kind, desc = (m.group(1), m.group(2)) if m else ("string", text)
        words = [w.strip().lower() for w in re.split(r"[,\s]+", kind) if w.strip()]
        t = next((w for w in words if w in TYPES), "string")
        prop = {"type": t, "description": desc.strip()}
        if t == "array":
            prop["items"] = {"type": "string"}
        props[re.sub(r"[^A-Za-z0-9_.-]", "_", name)[:64]] = prop
        if "optional" not in kind.lower() and "optional" not in desc.lower()[:40]:
            required.append(name)
    out = {"type": "object", "properties": props}
    if required:
        out["required"] = [r for r in required if r in props]
    return out


def tool_name(name: str) -> str:
    return re.sub(r"[^A-Za-z0-9_-]", "_", name.strip())[:48]


def main(src: str):
    data = json.loads(Path(src).read_text())
    by_name = {}
    for s in data:
        if s["name"] in SERVERS and s["name"] not in by_name:
            by_name[s["name"]] = s
    missing = sorted(set(SERVERS) - set(by_name))
    if missing:
        sys.exit(f"not in the dataset: {missing}")
    servers = []
    for src_name, wire in sorted(SERVERS.items(), key=lambda kv: kv[1]):
        s = by_name[src_name]
        seen, tools = set(), []
        for t in s.get("tools", []):
            n = tool_name(t["name"])
            if not n or n in seen:
                continue
            seen.add(n)
            tools.append({"name": n, "description": (t.get("description") or "").strip(), "inputSchema": schema(t.get("parameter"))})
            if len(tools) == CAP:
                break
        servers.append({"name": wire, "source": src_name, "url": s.get("url", ""), "description": (s.get("summary") or s.get("description") or "").strip(), "tools": tools})
    out = {
        "source": "MCP-Zero MCP-tools dataset (MIT), https://github.com/xfey/MCP-Zero",
        "cap_per_server": CAP,
        "servers": servers,
    }
    dest = Path(__file__).with_name("pool.json")
    dest.write_text(json.dumps(out, indent=1, ensure_ascii=False) + "\n")
    n = sum(len(s["tools"]) for s in servers)
    chars = sum(len(json.dumps(t)) for s in servers for t in s["tools"])
    print(f"{dest}: {len(servers)} servers, {n} tools, ~{chars // 4} tokens of schema")


if __name__ == "__main__":
    main(sys.argv[1])
