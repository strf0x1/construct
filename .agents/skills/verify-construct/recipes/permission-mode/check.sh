#!/usr/bin/env bash
set -euo pipefail
last="$(ls "$EVIDENCE"/requests/*.json | tail -1)"
grep -q 'outside readme text' "$last" || { echo "benign outside read was not auto-allowed"; exit 1; }
grep -q 'declined' "$last" || { echo "flagged command denial did not reach the model"; exit 1; }
grep -q '|permission_mode|.*"mode":"auto"' "$EVIDENCE/journal.txt" || { echo "no permission_mode row"; exit 1; }
grep -q '|access|.*"decision":"auto_allow".*"source":"auto_mode"' "$EVIDENCE/journal.txt" || { echo "no auto_allow row"; exit 1; }
grep -q '|access|.*"access":"execute".*"decision":"deny"' "$EVIDENCE/journal.txt" || { echo "no execute deny row"; exit 1; }
echo "ok: /mode auto badge shown, outside read auto-allowed, flagged command denied and journaled"
