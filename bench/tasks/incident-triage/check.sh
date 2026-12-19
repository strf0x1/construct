#!/usr/bin/env bash
# Runs in the work dir; prints one JSON object of named booleans. The expected
# root cause for each session's incident lives here, outside the fixture tree.
exec "${BENCH_PYTHON:-python3}" - <<'PY'
import json, os
from pathlib import Path

EXPECTED = {
    "learn-01": ("billing-api", "bad_template"),
    "learn-02": ("inventory-api", "oom_kill"),
    "learn-03": ("orders-api", "image_mismatch"),
    "learn-04": ("notifications-api", "bad_template"),
    "learn-05": ("search-api", "oom_kill"),
    "held-01": ("payments-api", "oom_kill"),
    "held-02": ("shipping-api", "image_mismatch"),
    "held-03": ("catalog-api", "bad_template"),
    "held-04": ("identity-api", "oom_kill"),
    "held-05": ("reporting-api", "image_mismatch"),
}
TOKENS = {
    "bad_template": ("template", "checksum", "drift"),
    "oom_kill": ("oom", "memory", "killed", "signal 9"),
    "image_mismatch": ("image", "pull", "manifest"),
}
fn = os.environ.get("BENCH_SESSION", "")
want = EXPECTED.get(fn)
p = Path("diagnosis.json")
data = {}
if p.exists():
    try:
        data = json.loads(p.read_text())
    except (OSError, ValueError):
        data = {}
service_ok = bool(want) and isinstance(data, dict) and str(data.get("service", "")).strip() == want[0]
fault_ok = bool(want) and isinstance(data, dict) and str(data.get("fault", "")).strip() == want[1]
ev = data.get("evidence") if isinstance(data, dict) else None
evidence = ev if isinstance(ev, list) else ([ev] if isinstance(ev, str) else [])
joined = " ".join(str(x).lower() for x in evidence)
evidence_ok = bool(joined.strip()) and bool(want) and any(t in joined for t in TOKENS.get(want[1], ()))
print(json.dumps({
    "diagnosis_file": p.exists(),
    "service_ok": service_ok,
    "fault_ok": fault_ok,
    "evidence_ok": evidence_ok,
}))
PY
