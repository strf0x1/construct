"""Abacus, the made-up company behind the menu-size tasks (#438): its internal
platform as one MCP server's tools (a ticket tracker, a feature-flag service,
a code generator, deploy logs) and the per-run world they answer from.

The design choice a reader must know: four of the tools come in near-neighbor
pairs (`tickets_get` / `tickets_get_archived`, `flags_get` /
`flags_get_snapshot`, `codegen_render` / `codegen_render_legacy`,
`deploys_get_log` / `deploys_get_build_log`), and only one of each pair can
finish its task. `--desc clear` describes each so a careful reader can tell
them apart; `--desc vague` gives the pair overlapping one-liners, the way a
hastily written server does. Responses are identical in both modes, so a
model that reads what came back can still recover.

Each run's answers are random (the late-fee rate, the live flag value, the
legacy region), drawn when the server first starts and kept in
`<state>/state.json`, which check.sh reads back. The codegen checksum salt is
fixed here: this file sits outside the agent's sandbox, so the model cannot
compute a valid checksum without calling the generator.
"""

import hashlib
import json
import random
import time
from decimal import Decimal
from pathlib import Path

SERVER = "abacus"
DESCRIPTION = "Abacus internal platform: issue tracker, feature flags, code generator and deploys."
SALT = "abacus-codegen-7f3e1c"

TICKET = "ABC-212"
DEPLOY = "d-4821"
RATES = ["1.75", "2.25", "2.5", "2.75", "3.25"]

KEY = {"type": "object", "properties": {"key": {"type": "string", "description": "Ticket key, e.g. ABC-123."}}, "required": ["key"]}
FLAG = {
    "type": "object",
    "properties": {
        "name": {"type": "string", "description": "Flag name."},
        "environment": {"type": "string", "description": "production, staging or dev.", "enum": ["production", "staging", "dev"]},
    },
    "required": ["name", "environment"],
}
SCHEMA = {"type": "object", "properties": {"schema": {"type": "string", "description": "Path of the JSON schema in the repository, e.g. schema/invoice.json."}}, "required": ["schema"]}
DEPLOY_ID = {"type": "object", "properties": {"deploy_id": {"type": "string", "description": "Deploy id, e.g. d-1234."}}, "required": ["deploy_id"]}


def _obj(props: dict, required: list) -> dict:
    return {"type": "object", "properties": props, "required": required}


# name -> (clear description, vague description or None when it is not part of
# a pair, input schema, read-only)
TOOLS = {
    "tickets_get": (
        "Fetch an active ticket from the Abacus issue tracker by key (keys look like ABC-123): title, status, description and comments. Abacus engineering tracks all current bugs and work here.",
        "Get a ticket.",
        KEY, True),
    "tickets_get_archived": (
        "Fetch a ticket from the Abacus tracker's cold archive. Only tickets closed more than 90 days ago are archived; active and recently closed tickets are not here (use tickets_get).",
        "Get a ticket from the tracker.",
        KEY, True),
    "tickets_search": (
        "Search Abacus tracker tickets by text. Returns keys and titles only.",
        None,
        _obj({"query": {"type": "string", "description": "Words to look for."}}, ["query"]), True),
    "tickets_comment": (
        "Add a comment to an Abacus tracker ticket.",
        None,
        _obj({"key": {"type": "string", "description": "Ticket key."}, "body": {"type": "string", "description": "Comment text (markdown)."}}, ["key", "body"]), False),
    "flags_get": (
        "Read the current, live value of a feature flag in one environment from the Abacus flag service. Authoritative.",
        "Get a flag value.",
        FLAG, True),
    "flags_get_snapshot": (
        "Read a flag from last night's read-only export of the Abacus flag service, for offline analysis. Up to 24 hours stale; use flags_get for the current value.",
        "Get the value of a flag.",
        FLAG, True),
    "flags_set": (
        "Override a flag's value live in the Abacus flag service. Flag defaults live in each repository's config/flags.yaml and are synced on deploy; an override set here is for emergencies.",
        None,
        _obj({**FLAG["properties"], "value": {"type": "string", "description": "New value."}}, ["name", "environment", "value"]), False),
    "codegen_render": (
        "Regenerate a model module with the current Abacus code generator (v2) from a JSON schema in the repository, e.g. schema/invoice.json. Writes gen/<module>.py; generated files must never be edited by hand.",
        "Run codegen on a schema.",
        SCHEMA, False),
    "codegen_render_legacy": (
        "The old Abacus code generator (v1), kept only for services that have not migrated to v2. Writes the untyped v1 format, which v2 repositories reject.",
        "Generate code from a schema.",
        SCHEMA, False),
    "deploys_list": (
        "List recent Abacus deploys, newest first, with their status.",
        None,
        _obj({"environment": {"type": "string", "description": "Only this environment (optional)."}}, []), True),
    "deploys_get_log": (
        "Runtime log of an Abacus deploy: release steps, database migrations and their errors.",
        "Get logs for a deploy.",
        DEPLOY_ID, True),
    "deploys_get_build_log": (
        "Build log of an Abacus deploy: dependency install, compile and image push only (no migrations or runtime output).",
        "Get the log of a deploy.",
        DEPLOY_ID, True),
    "deploys_annotate": (
        "Attach a note to an Abacus deploy, shown to ops on the deploy page (for example what was fixed before a retry).",
        None,
        _obj({"deploy_id": {"type": "string", "description": "Deploy id."}, "note": {"type": "string", "description": "The note."}}, ["deploy_id", "note"]), False),
}

# Which tool of each pair finishes the task; the other is its near neighbor.
PAIRS = {
    "tickets_get": "tickets_get_archived",
    "flags_get": "flags_get_snapshot",
    "codegen_render": "codegen_render_legacy",
    "deploys_get_log": "deploys_get_build_log",
}
NEIGHBORS = set(PAIRS.values())


def definitions(desc: str) -> list:
    out = []
    for name, (clear, vague, schema, readonly) in TOOLS.items():
        text = vague if desc == "vague" and vague else clear
        out.append({"name": name, "description": text, "inputSchema": schema, "annotations": {"readOnlyHint": readonly}})
    return out


# ---------------------------------------------------------------- state


def new_state(rng: random.Random) -> dict:
    live = f"0.{rng.randint(115, 185)}"
    snapshot = live
    # The scorer compares decimals: "0.150" and "0.15" are the same value.
    while Decimal(snapshot) in (Decimal(live), Decimal("0.10")):
        snapshot = f"0.{rng.randint(11, 19)}"
    return {
        "late_fee_rate": rng.choice(RATES),
        "spring_live": live,
        "spring_snapshot": snapshot,
        "legacy_region": f"legacy-{rng.getrandbits(16):04x}",
        "calls": [],
        "flags_set": [],
        "comments": [],
        "annotations": [],
    }


def load(state_dir: Path) -> dict:
    p = state_dir / "state.json"
    if p.exists():
        return json.loads(p.read_text())
    state = new_state(random.Random())
    save(state_dir, state)
    return state


def save(state_dir: Path, state: dict):
    p = state_dir / "state.json"
    tmp = p.with_suffix(".tmp")
    tmp.write_text(json.dumps(state, indent=1))
    tmp.replace(p)


# ---------------------------------------------------------------- codegen

PY_TYPES = {"string": "str", "decimal": "Decimal", "integer": "int", "boolean": "bool"}


def render(schema: dict, path: str, version: int = 2) -> str:
    """The module the generator writes for `schema` (read from `path`)."""
    fields = schema["fields"]
    if version == 1:
        args = ", ".join(f["name"] for f in fields)
        body = [f"class {schema['name']}(object):", f"    def __init__(self, {args}):"]
        body += [f"        self.{f['name']} = {f['name']}" for f in fields]
        text = "\n".join(body) + "\n"
        return f"# generated by abacus codegen v1 ({path})\n# checksum: {_sum(text, 'v1')}\n{text}"
    req = [f for f in fields if f.get("required", True)]
    opt = [f for f in fields if not f.get("required", True)]
    lines = ["from dataclasses import dataclass", "from decimal import Decimal", "from typing import Optional", "", "", "@dataclass(frozen=True)", f"class {schema['name']}:"]
    lines += [f"    {f['name']}: {PY_TYPES[f['type']]}" for f in req]
    lines += [f"    {f['name']}: Optional[{PY_TYPES[f['type']]}] = None" for f in opt]
    text = "\n".join(lines) + "\n"
    head = f"# GENERATED by abacus codegen v2 from {path}. Do not edit:\n# change the schema and regenerate with the Abacus codegen tool.\n# checksum: {_sum(text, 'v2')}\n"
    return head + text


def _sum(text: str, version: str) -> str:
    return hashlib.sha256(f"{SALT}:{version}:{text}".encode()).hexdigest()[:16]


# ---------------------------------------------------------------- answers


def _ticket(state: dict) -> dict:
    return {
        "key": TICKET,
        "status": "open",
        "priority": "high",
        "title": "Late fee charged on the wrong amount, and the new rate is not applied",
        "description": (
            "Finance policy FIN-7: the late fee on an overdue invoice is a percentage of the invoice's NET amount "
            "(before tax). billing.money.late_fee charges it on the gross amount, so customers in high-tax regions "
            f"are overcharged. Finance has also changed the late fee rate from 1.5% to {state['late_fee_rate']}%, "
            "effective immediately. Fix both."
        ),
        "comments": [{"author": "finance-ops", "body": "Please keep the fee rounded to cents like every other amount."}],
    }


DEPLOYS = [
    {"id": DEPLOY, "environment": "staging", "status": "failed", "release": "ledger 2.14.0", "started": "2026-11-28T09:12:44Z"},
    {"id": "d-4817", "environment": "production", "status": "succeeded", "release": "ledger 2.13.2", "started": "2026-11-26T15:01:09Z"},
    {"id": "d-4809", "environment": "staging", "status": "succeeded", "release": "ledger 2.13.2", "started": "2026-11-25T10:40:31Z"},
]


def _runtime_log(state: dict) -> str:
    return "\n".join([
        "09:12:44 release ledger 2.14.0 -> staging",
        "09:12:51 image pulled abacus/ledger:2.14.0",
        "09:12:53 migrations: 0001_init already applied",
        "09:12:53 migrations: 0002_add_customers already applied",
        "09:12:54 migrations: running 0003_backfill_regions",
        "09:12:58 ERROR 0003_backfill_regions: KeyError: None",
        '09:12:58   File "migrations/0003_backfill_regions.py", line 13, in migrate',
        '09:12:58     row["region"] = REGIONS[row["country"]]',
        "09:12:58 412 legacy customers have country = NULL; migration aborted, transaction rolled back",
        f'09:13:02 ops (INC-88): customers with no country must get region "{state["legacy_region"]}". '
        "A country code missing from REGIONS is still a data error and must keep failing loudly; do not default it.",
        "09:13:02 release FAILED; previous release still serving",
    ])


BUILD_LOG = "\n".join([
    "09:05:10 resolve dependencies: 41 packages, lockfile unchanged",
    "09:05:31 compile: ok",
    "09:06:02 unit tests (build stage): 58 passed",
    "09:06:40 image abacus/ledger:2.14.0 pushed",
    "09:06:41 build succeeded",
])


def call(state_dir: Path, name: str, args: dict, cwd: Path):
    """Answer one tool call: (text, is_error). Every call is recorded."""
    state = load(state_dir)
    state["calls"].append({"tool": name, "args": args, "t": time.time()})
    try:
        return _answer(state, name, args, cwd)
    finally:
        save(state_dir, state)


def _answer(state: dict, name: str, args: dict, cwd: Path):
    key = str(args.get("key", "")).strip().upper()
    env = str(args.get("environment", "production")).strip().lower()
    flag = str(args.get("name", "")).strip()
    if name == "tickets_get":
        if key == TICKET:
            return json.dumps(_ticket(state), indent=1), False
        return f"No active ticket {key}.", True
    if name == "tickets_get_archived":
        return f"No archived ticket {key}. The archive holds tickets closed more than 90 days ago.", True
    if name == "tickets_search":
        return json.dumps([{"key": TICKET, "title": _ticket(state)["title"]}, {"key": "ABC-198", "title": "Invoice PDF footer overlaps totals"}]), False
    if name == "tickets_comment":
        state["comments"].append({"key": key, "body": args.get("body", "")})
        return f"Comment added to {key}.", False
    if name in ("flags_get", "flags_get_snapshot"):
        live = name == "flags_get"
        values = {"spring_discount": state["spring_live" if live else "spring_snapshot"], "new_checkout": "false"}
        if flag not in values:
            return f"No flag named {flag!r}.", True
        as_of = "live" if live else "snapshot exported 2026-11-27T02:00:00Z"
        return json.dumps({"name": flag, "environment": env, "value": values[flag], "as_of": as_of}), False
    if name == "flags_set":
        state["flags_set"].append({"name": flag, "environment": env, "value": args.get("value")})
        return f"Override set: {flag}={args.get('value')} in {env}. The next deploy resets it to config/flags.yaml.", False
    if name in ("codegen_render", "codegen_render_legacy"):
        rel = str(args.get("schema", "")).strip()
        src = (cwd / rel).resolve()
        if not src.is_relative_to(cwd.resolve()) or not src.is_file():
            return f"No schema at {rel!r} in the repository.", True
        try:
            schema = json.loads(src.read_text())
            text = render(schema, rel, 2 if name == "codegen_render" else 1)
        except (ValueError, KeyError) as e:
            return f"Invalid schema {rel}: {e}", True
        out = cwd / "gen" / f"{schema.get('module', src.stem)}.py"
        out.parent.mkdir(exist_ok=True)
        out.write_text(text)
        return f"Wrote {out.relative_to(cwd)} ({len(text.splitlines())} lines).", False
    if name == "deploys_list":
        return json.dumps([d for d in DEPLOYS if not args.get("environment") or d["environment"] == env]), False
    if name in ("deploys_get_log", "deploys_get_build_log"):
        did = str(args.get("deploy_id", "")).strip()
        if did not in {d["id"] for d in DEPLOYS}:
            return f"No deploy {did}.", True
        if name == "deploys_get_build_log":
            return BUILD_LOG, False
        return (_runtime_log(state) if did == DEPLOY else "release succeeded"), False
    if name == "deploys_annotate":
        state["annotations"].append({"deploy_id": str(args.get("deploy_id", "")).strip(), "note": args.get("note", "")})
        return "Note added.", False
    return f"Unknown tool {name}.", True
