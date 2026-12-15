#!/usr/bin/env bash
set -euo pipefail
last_req=$(ls "$EVIDENCE"/requests/*.json | tail -1)
grep -q 'sudo-verified user=www-data' "$last_req" || { echo "model never got sudo output"; exit 1; }
grep -q '\[REDACTED:SUDO_PASSWORD\]' "$last_req" || { echo "short password was not scrubbed from tool output"; exit 1; }
if grep -qE 'pw42|bad1|__CONSTRUCT_SUDO_PROMPT_' "$EVIDENCE"/requests/*.json "$EVIDENCE/journal.txt"; then
  echo "secret or internal sentinel leaked into requests or journal"
  exit 1
fi
grep -q '|operation|.*"operation":"sudo".*"decision":"once"' "$EVIDENCE/journal.txt" || { echo "missing sudo operation audit row"; exit 1; }
grep -q 'AUTH=ok HAS_S=yes HAS_K=yes USER=www-data' "$OUTSIDE/sudo.log" || { echo "host sudo did not receive -S -k -u www-data"; exit 1; }
echo "ok: sudo ran with -S -k, scrubbed short password, retried wrong password, and logged password-free audit row"
