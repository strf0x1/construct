set -eu
root=${EVIDENCE%%/.verify/*}
[ "$(wc -l < "$EVIDENCE/requests.jsonl")" -eq 1 ]
# The view must be what the model really got: compare the command's text with the request.
(cd "$WORK" && CONSTRUCT_HOME="$CHOME" "$root/target/debug/construct" prompt --raw) > "$EVIDENCE/raw-prompt.txt"
python3 -I - "$EVIDENCE" <<'PY'
import json, pathlib, sys
e = pathlib.Path(sys.argv[1])
body = json.loads(next(iter(sorted((e / "requests").glob("req-*.json")))).read_text())
content = body["messages"][0]["content"]
sent = content if isinstance(content, str) else "".join(p["text"] for p in content)
assert sent == (e / "raw-prompt.txt").read_text(), "construct prompt --raw is not what was sent"
assert "House rules" in sent and "truncated" in sent
PY
echo "ok: one request, and construct prompt --raw is byte for byte its system message"
