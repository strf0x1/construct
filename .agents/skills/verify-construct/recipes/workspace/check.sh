# The workspace row showed the session cwd and the checked-out branch.
set -e
plain=$(sed 's/⟦[^⟧]*⟧//g' "$EVIDENCE/transcript.txt")
grep -q '▸ ' <<<"$plain" || { echo "workspace row missing"; exit 1; }
grep -q 'work  ⎇ feat/workspace-context' <<<"$plain" || { echo "cwd or branch missing from workspace row"; cat "$EVIDENCE/transcript.txt"; exit 1; }
grep -q 'noted' <<<"$plain" || { echo "reply missing"; exit 1; }
branch=$(git -C "$WORK" rev-parse --abbrev-ref HEAD)
[ "$branch" = "feat/workspace-context" ] || { echo "setup branch is $branch"; exit 1; }
echo "ok: workspace row shows the cwd tail and branch $branch"
