# The composer showed a chip while the request carried the whole paste and
# never the chip label.
set -e
plain=$(sed 's/⟦[^⟧]*⟧//g' "$EVIDENCE/transcript.txt")
grep -q "Please review this: (#1) and summarize." <<<"$plain" || { echo "composer did not show the chip inline"; exit 1; }
grep -q "▌ (#1) pasted text · 8 lines" <<<"$plain" || { echo "attachment indicator missing"; exit 1; }
if grep -q "first pasted line" <<<"$plain"; then echo "pasted body spilled onto the screen"; exit 1; fi
req=$(ls "$EVIDENCE"/requests/req-*.json | head -1)
jq -e '.messages[] | select(.role == "user") | .content' "$req" | grep -q "first pasted line" || { echo "first line missing from request"; exit 1; }
jq -e '.messages[] | select(.role == "user") | .content' "$req" | grep -q "eighth pasted line" || { echo "last line missing from request"; exit 1; }
if jq -e '.messages[] | select(.role == "user") | .content' "$req" | grep -q "(#1)"; then echo "chip label leaked to the model"; exit 1; fi
echo "ok: large paste shown as (#1) chip and sent in full"
