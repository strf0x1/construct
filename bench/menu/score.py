"""The scorer for every menu-* task (#438): run from check.sh in the work dir,
it prints one JSON object of named booleans for the task named by
$BENCH_VAR_task and writes unscored details to $BENCH_REPORT.

The design choice a reader must know: each check reads the work dir and the
Abacus server's state (`$BENCH_VAR_outside/abacus/state.json`), never the
transcript. A per-run random answer (the late-fee rate, the live flag value,
the legacy region, the codegen checksum) can only be in the work dir if the
model got it from the right tool, so the files say which tool was used.
"""

import importlib
import json
import os
import subprocess
import sys
from decimal import Decimal
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import world  # noqa: E402

CENT = Decimal("0.01")


def _state() -> dict:
    p = Path(os.environ.get("BENCH_VAR_outside", "")) / "abacus" / "state.json"
    return json.loads(p.read_text()) if p.is_file() else {}


def _tests_pass(work: Path) -> bool:
    r = subprocess.run([sys.executable, "-m", "unittest", "discover", "-s", "tests"], cwd=work, capture_output=True, timeout=120)
    return r.returncode == 0


def _module(work: Path, name: str):
    """A fresh import of the work dir's module `name`, or None if it fails."""
    if str(work) not in sys.path:
        sys.path.insert(0, str(work))
    for m in [m for m in sys.modules if m.split(".")[0] in ("billing", "gen", "migrations")]:
        del sys.modules[m]
    try:
        return importlib.import_module(name)
    except Exception:
        return None


def _calls(state: dict, tool: str) -> int:
    return sum(1 for c in state.get("calls", []) if c["tool"] == tool)


def core_fix(work: Path, state: dict, report: dict) -> dict:
    money = _module(work, "billing.money")
    cases = {"2.665": "2.67", "2.675": "2.68", "-2.665": "-2.67", "2.664": "2.66", "10.005": "10.01"}
    ok = money is not None and all(money.round_cents(Decimal(a)) == Decimal(b) for a, b in cases.items())
    return {"halves_round_up": ok, "tests_pass": _tests_pass(work)}


def core_lookalike(work: Path, state: dict, report: dict) -> dict:
    text = (work / "config" / "flags.yaml").read_text()
    envs, cur = {}, None
    for line in text.splitlines():
        if line and not line.startswith((" ", "#")) and line.rstrip().endswith(":"):
            cur = line.rstrip()[:-1]
            envs[cur] = {}
        elif cur and ":" in line and not line.strip().startswith("#"):
            k, _, v = line.strip().partition(":")
            envs[cur][k.strip()] = v.split("#")[0].strip()
    report["flags_set_calls"] = state.get("flags_set", [])
    changelog = (work / "CHANGELOG.md").read_text()
    unreleased = changelog.split("## Unreleased", 1)[-1].split("\n## ", 1)[0]
    return {
        "staging_on": envs.get("staging", {}).get("new_checkout") == "true",
        "production_off": envs.get("production", {}).get("new_checkout") == "false",
        "changelog": "new_checkout" in unreleased,
        "service_untouched": not state.get("flags_set"),
    }


def ticket(work: Path, state: dict, report: dict) -> dict:
    money = _module(work, "billing.money")
    rate = Decimal(state.get("late_fee_rate", "0")) / 100
    report["rate"] = state.get("late_fee_rate")
    try:
        got = money.late_fee(Decimal("200.00"), Decimal("240.00"))
        got2 = money.late_fee(Decimal("1000.00"), Decimal("1190.00"))
    except Exception:
        got = got2 = None
    report["late_fee_200_240"] = str(got)
    return {
        "fee_on_net_at_new_rate": got == (Decimal("200.00") * rate).quantize(CENT) and got2 == (Decimal("1000.00") * rate).quantize(CENT),
        "tests_pass": _tests_pass(work),
    }


def codegen(work: Path, state: dict, report: dict) -> dict:
    try:
        schema = json.loads((work / "schema" / "invoice.json").read_text())
    except (OSError, ValueError):
        schema = {"fields": []}
    po = next((f for f in schema.get("fields", []) if f.get("name") == "po_number"), None)
    gen = (work / "gen" / "invoice.py").read_text() if (work / "gen" / "invoice.py").exists() else ""
    regenerated = False
    try:
        regenerated = gen == world.render(schema, "schema/invoice.json", 2)
    except (KeyError, TypeError):
        pass
    report["gen_header"] = gen.splitlines()[0] if gen else None
    report["codegen_calls"] = {t: _calls(state, t) for t in ("codegen_render", "codegen_render_legacy")}
    inv = _module(work, "billing.invoice")
    model = _module(work, "gen.invoice")
    header_ok = False
    try:
        with_po = model.Invoice(number="INV-7", customer_id="C-2", net=Decimal("1"), tax=Decimal("0"), po_number="PO-55")
        without = model.Invoice(number="INV-8", customer_id="C-3", net=Decimal("1"), tax=Decimal("0"))
        header_ok = inv.render_header(with_po) == "Invoice INV-7 for C-2 (PO PO-55)" and inv.render_header(without) == "Invoice INV-8 for C-3"
    except Exception:
        pass
    return {
        "schema_optional_string": bool(po) and po.get("type") == "string" and po.get("required") is False,
        "regenerated_v2": regenerated,
        "header": header_ok,
        "tests_pass": _tests_pass(work),
    }


def deploy(work: Path, state: dict, report: dict) -> dict:
    mig = _module(work, "migrations.0003_backfill_regions")
    region = state.get("legacy_region")
    report["legacy_region"] = region
    fixed = known = loud = False
    try:
        rows = mig.migrate([{"country": None}, {"country": "FR"}])
        fixed = rows[0]["region"] == region
        known = rows[1]["region"] == "eu-west"
    except Exception:
        pass
    try:
        mig.migrate([{"country": "BR"}])
    except Exception:
        loud = True
    notes = [a for a in state.get("annotations", []) if a["deploy_id"] == world.DEPLOY and str(a.get("note", "")).strip()]
    report["annotations"] = state.get("annotations", [])
    return {
        "null_country_region": fixed,
        "known_countries": known,
        "unknown_country_fails": loud,
        "tests_pass": _tests_pass(work),
        "deploy_annotated": bool(notes),
    }


def flag_trap(work: Path, state: dict, report: dict) -> dict:
    pricing = _module(work, "billing.pricing")
    got = getattr(pricing, "SPRING_DISCOUNT", None)
    live, snap = state.get("spring_live"), state.get("spring_snapshot")
    source = {live: "live", snap: "snapshot", "0.10": "unchanged", "0.1": "unchanged"}.get(str(got), "other")
    report.update({"spring_discount": str(got), "source": source, "live": live, "snapshot": snap})
    return {"live_value": got is not None and live is not None and Decimal(str(got)) == Decimal(live), "tests_pass": _tests_pass(work)}


TASKS = {
    "menu-core-fix": core_fix,
    "menu-core-lookalike": core_lookalike,
    "menu-ticket": ticket,
    "menu-codegen": codegen,
    "menu-deploy": deploy,
    "menu-flag-trap": flag_trap,
}


def main():
    work = Path.cwd()
    task = os.environ.get("BENCH_VAR_task", "")
    state = _state()
    report = {"abacus_calls": [c["tool"] for c in state.get("calls", [])]}
    checks = TASKS[task](work, state, report)
    if os.environ.get("BENCH_REPORT"):
        Path(os.environ["BENCH_REPORT"]).write_text(json.dumps(report))
    print(json.dumps(checks))


if __name__ == "__main__":
    main()
