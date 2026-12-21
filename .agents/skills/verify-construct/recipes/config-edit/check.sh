# The file holds the inert and once changes with the user's comments, the
# session grant wrote nothing but stayed reachable, and the journal has one
# operation row per change.
set -e
grep -q '^# my settings$' "$CHOME/config.toml" || { echo "the user's comment is gone"; exit 1; }
grep -q '^model = "second-model" # the one I like$' "$CHOME/config.toml" || { echo "the model edit didn't land"; exit 1; }
grep -q 'elsewhere.example' "$CHOME/config.toml" || { echo "the approved provider edit didn't land"; exit 1; }
if grep -q 'allow_write' "$CHOME/config.toml"; then echo "the session answer wrote allow_write"; exit 1; fi
grep -q 'written through the session grant' "$OUTSIDE/session.txt" || { echo "the session grant did not stay reachable"; exit 1; }
grep -q 'model: applied (next session)' "$EVIDENCE"/requests/*.json || { echo "the model was not told the model applied"; exit 1; }
grep -q 'providers.work: approved' "$EVIDENCE"/requests/*.json || { echo "the model was not told the provider was approved"; exit 1; }
grep -q 'sandbox.allow_write: approved for this session (not written)' "$EVIDENCE"/requests/*.json || { echo "the model was not told the grant was session-only"; exit 1; }
grep -q 'mode = "off"' "$CHOME/config.toml" || { echo "the approved sandbox mode off didn't land"; exit 1; }
grep -q 'sandbox.mode: approved (next session)' "$EVIDENCE"/requests/*.json || { echo "the model was not told sandbox mode was approved"; exit 1; }
rows="$(grep '|operation|' "$EVIDENCE/journal.txt")"
printf '%s' "$rows" | grep -q '"operation":"config.edit","scope":"model".*"decision":"applied"' || { echo "no applied model row: $rows"; exit 1; }
printf '%s' "$rows" | grep -q '"scope":"providers.work".*"decision":"approved"' || { echo "no approved provider row: $rows"; exit 1; }
printf '%s' "$rows" | grep -q '"scope":"sandbox.allow_write".*"decision":"approved".*"reason":"session only; config.toml not written"' || { echo "no session allow_write row: $rows"; exit 1; }
printf '%s' "$rows" | grep -q '"scope":"sandbox.mode".*"decision":"approved"' || { echo "no approved sandbox.mode row: $rows"; exit 1; }
echo "ok: inert model applied, provider approved with WORK_KEY named, session allow_write stayed live without writing, sandbox.mode off asked alone in red; comments kept; four config.edit rows"
