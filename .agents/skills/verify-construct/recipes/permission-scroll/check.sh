# The command was denied, not run: the journal holds the decision, and the
# model's next request carries the denial as the tool result.
set -e
grep -q '|access|.*"decision":"deny"' "$EVIDENCE/journal.txt" || { echo "no access row with decision deny"; exit 1; }
grep -l 'declined' "$EVIDENCE"/requests/*.json >/dev/null || { echo "the model was never told the command was declined"; exit 1; }
echo "ok: access row decision=deny; the model was told it was declined"