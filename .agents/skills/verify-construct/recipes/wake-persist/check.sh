#!/usr/bin/env bash
set -euo pipefail
grep -q '^\[\[wakes\]\]$' "$CHOME/config.toml"
grep -q '^name = "nightly"$' "$CHOME/config.toml"
grep -q '^every = "24h"$' "$CHOME/config.toml"
python3 - "$EVIDENCE" <<'PY'
import json
import pathlib
import sys

root = pathlib.Path(sys.argv[1])
events = [json.loads(line.split('|', 3)[3]) for line in (root / 'journal.txt').read_text().splitlines()]
decisions = [e for e in events if e.get('event') == 'operation']
assert len(decisions) == 1, decisions
assert decisions[0]['operation'] == 'wake.persist' and decisions[0]['decision'] == 'once', decisions
assert 'name = "nightly"' in decisions[0]['detail'], decisions
ends = [e for e in events if e.get('event') == 'tool_end' and e.get('name') == 'wake']
assert len(ends) == 1 and ends[0]['ok'], ends
print('ok: approved persistent wake written to config.toml; operation journaled as once')
PY
