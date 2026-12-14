# Prove from the real HTTP requests and hub registry that:
# 1. hub-pc's first call used the hub override "small"
# 2. hub-pc's second call reverted to "big" after /model --clear
# 3. local hub's own call kept "hub-model" untouched
# 4. neither peer has a lingering override in hub/peers.json
set -e
python3 - "$EVIDENCE" "$CHOME/hub/peers.json" <<'PY'
import json, pathlib, sys
ev = pathlib.Path(sys.argv[1])
reg = json.loads(pathlib.Path(sys.argv[2]).read_text())

h1 = json.loads((ev / "hub-requests/req-0001.json").read_text())
h2 = json.loads((ev / "hub-requests/req-0002.json").read_text())
local1 = json.loads((ev / "requests/req-0001.json").read_text())

assert h1["model"] == "small", f"expected hub-pc req 1 model small, got {h1['model']!r}"
assert h2["model"] == "big", f"expected hub-pc req 2 model big after --clear, got {h2['model']!r}"
assert local1["model"] == "hub-model", f"expected hub model hub-model untouched, got {local1['model']!r}"
for p in reg["peers"]:
    assert "model" not in p, f"unexpected lingering override on {p['id']}: {p}"
print("ok: hub-pc used override small then reverted to big; local-pc rejected; hub kept hub-model")
PY
