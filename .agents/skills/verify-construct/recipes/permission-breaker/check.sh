# The approved path ran past the stop; the never-approved one was refused
# unrun; both answers are in the journal.
set -e
last="$(ls "$EVIDENCE"/requests/*.json | tail -1)"
grep -q '3 shell calls this turn were blocked' "$last" || { echo "the breaker never tripped"; exit 1; }
[ "$(grep -o 'other.txt' "$last" | wc -l)" -ge 2 ] || { echo "the approved path did not run past the stop"; exit 1; }
grep -q 'sandbox: not run' "$last" || { echo "the never-approved path was not refused"; exit 1; }
[ "$(grep -c '|access|.*"decision":"once"' "$EVIDENCE/journal.txt")" -eq 2 ] || { echo "expected two once rows"; exit 1; }
echo "ok: approved path asked and ran past the stop; new path refused; two once rows"
