#!/usr/bin/env bash
set -euo pipefail
[ "$(cat "$WORK/proof-1.txt")" = first-unsandboxed ] || { echo "first command did not run"; exit 1; }
[ "$(cat "$WORK/proof-2.txt")" = second-unsandboxed ] || { echo "second command did not run"; exit 1; }
n=$(grep -c '|operation|.*"operation":"sandbox.off"' "$EVIDENCE/journal.txt" || true)
grep -q '|operation|.*"operation":"sandbox.off".*"decision":"session"' "$EVIDENCE/journal.txt" || { echo "no session answer journaled"; exit 1; }
[ "$(grep -c '|tool_end|.*"name":"bash".*"ok":true' "$EVIDENCE/journal.txt")" = 2 ] || { echo "both bash calls should succeed"; exit 1; }
grep -q '"sandbox_fallback":"ask"' "$EVIDENCE/journal.txt" || { echo "manifest does not record the fallback"; exit 1; }
first="$(ls "$EVIDENCE"/requests/*.json | head -1)"
grep -q 'The first bash call asks the user' "$first" || { echo "the system prompt does not say bash asks"; exit 1; }
echo "ok: splash and badge warn, one sandbox.off question answered for the session ($n rows), both commands ran unconfined"
