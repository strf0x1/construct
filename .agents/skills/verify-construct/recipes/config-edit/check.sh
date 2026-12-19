# The file holds both changes with the user's comments, the model was told
# what became of each key, and the journal has one operation row per change.
set -e
grep -q '^# my settings$' "$CHOME/config.toml" || { echo "the user's comment is gone"; exit 1; }
grep -q '^model = "second-model" # the one I like$' "$CHOME/config.toml" || { echo "the model edit didn't land"; exit 1; }
grep -q 'elsewhere.example' "$CHOME/config.toml" || { echo "the approved provider edit didn't land"; exit 1; }
grep -q 'model: applied (next session)' "$EVIDENCE"/requests/*.json || { echo "the model was not told the model applied"; exit 1; }
grep -q 'providers.work: approved' "$EVIDENCE"/requests/*.json || { echo "the model was not told the provider was approved"; exit 1; }
rows="$(grep '|operation|' "$EVIDENCE/journal.txt")"
printf '%s' "$rows" | grep -q '"operation":"config.edit","scope":"model".*"decision":"applied"' || { echo "no applied model row: $rows"; exit 1; }
printf '%s' "$rows" | grep -q '"scope":"providers.work".*"decision":"approved"' || { echo "no approved provider row: $rows"; exit 1; }
echo "ok: inert model applied, provider approved with WORK_KEY named; comments kept; two config.edit rows"
