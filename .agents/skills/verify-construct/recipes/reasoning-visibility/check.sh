# Reasoning visibility (#522): summary settles to a faint line without the
# thought text, alt-t and /thinking hide/expand it, and the journal keeps the
# thought whatever the screen showed.
set -e
strip() { sed 's/⟦[^⟧]*⟧//g'; }
sec() { sed -n "/^--- snap $1 @/,/^---\$/p" "$EVIDENCE/transcript.txt" | strip; }

summary=$(sec summary)
echo "$summary" | grep -q 'thought for' || { echo "summary lacks the settled line: $summary"; exit 1; }
if echo "$summary" | grep -q 'pondering'; then echo "summary leaks the thought text"; exit 1; fi

hidden=$(sec hidden)
if echo "$hidden" | grep -Eq 'thought for|pondering'; then echo "hidden still shows reasoning:"$'\n'"$hidden"; exit 1; fi

expanded=$(sec expanded)
echo "$expanded" | grep -q 'pondering the answer quietly' || { echo "expanded lacks the thought:"$'\n'"$expanded"; exit 1; }

grep -q 'pondering the answer quietly' "$EVIDENCE/journal.txt" || { echo "the journal lost the thought"; exit 1; }

echo "ok: summary settles to a line without the text; alt-t and /thinking control it; the journal keeps the thought"