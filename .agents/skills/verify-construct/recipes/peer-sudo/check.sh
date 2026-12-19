#!/usr/bin/env bash
set -euo pipefail
scratch=$(dirname "$WORK")
for _ in $(seq 200); do
  grep -q 'AUTH=ok HAS_S=yes HAS_K=yes' "$OUTSIDE/sudo.log" 2>/dev/null \
    && grep -rq 'sudo-verified' "$scratch/peer-requests" 2>/dev/null && break
  sleep 0.05
done
grep -q 'AUTH=ok HAS_S=yes HAS_K=yes' "$OUTSIDE/sudo.log" || { echo "peer host sudo did not authenticate"; cat "$OUTSIDE/sudo.log"; exit 1; }
grep -q 'AUTH=fail' "$OUTSIDE/sudo.log" || { echo "wrong password was not retried"; cat "$OUTSIDE/sudo.log"; exit 1; }
j=$(ls "$scratch"/peer-home/projects/*/journal.sqlite)
sqlite3 "$j" "select payload from events where type = 'operation'" | grep -q '"operation":"sudo".*"decision":"once"' \
  || { echo "missing password-free sudo operation row on the peer"; sqlite3 "$j" "select type, payload from events"; exit 1; }
if grep -rqE 'pw42|bad1' "$scratch/peer.log" "$scratch/hub.log" "$scratch/peer-mock/log.jsonl" "$scratch/peer-requests" "$EVIDENCE/transcript.txt" "$EVIDENCE/journal.txt"; then
  echo "secret leaked into peer/hub logs or evidence"; exit 1
fi
grep -rq 'sudo-verified' "$scratch/peer-requests" || { echo "model never saw the sudo result"; exit 1; }
echo "ok: peer sudo authenticated via masked hub dialog, retried wrong password, and leaked nothing"
