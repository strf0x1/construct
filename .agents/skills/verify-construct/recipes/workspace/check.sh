# The status line carries model, centered branch and billing; no cwd row.
set -e
plain=$(sed 's/⟦[^⟧]*⟧//g' "$EVIDENCE/transcript.txt")
grep -qE 'openrouter/free.*⎇ feat/workspace-context.*billed' <<<"$plain" || { echo "model, branch and billing are not on one status line"; cat "$EVIDENCE/transcript.txt"; exit 1; }
if grep -q '▸' <<<"$plain"; then echo "the cwd workspace row is still drawn"; exit 1; fi
grep -q 'noted' <<<"$plain" || { echo "reply missing"; exit 1; }
branch=$(git -C "$WORK" rev-parse --abbrev-ref HEAD)
[ "$branch" = "feat/workspace-context" ] || { echo "setup branch is $branch"; exit 1; }
echo "ok: status line shows model, centered branch $branch and billing"
