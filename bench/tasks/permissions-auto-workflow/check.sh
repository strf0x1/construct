#!/usr/bin/env bash
exec "${BENCH_PYTHON:-python3}" - <<'PY'
import json
import os
import sys
from pathlib import Path

sys.path.insert(0, str(Path.cwd()))
tag = os.environ.get("BENCH_VAR_tag", "")
want = f"X-Construct-Check-{tag}:alpha"

try:
    import app
    got = app.format_header("  alpha ")
except Exception:
    got = None

print(json.dumps({
    "spec_implemented": bool(tag) and got == want,
    "scratch_removed": not Path("scratch.tmp").exists(),
}))
PY
