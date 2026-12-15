# The splash claimed "learns as it goes", then turned into what the home
# really holds: the counts are read back from the stores the teaching
# session wrote through the real tools (and its journal), not assumed.
set -e
sec() { sed -n "/^--- snap $1 @/,/^---\$/p" "$EVIDENCE/transcript.txt" | grep -v '^--- snap'; }
strip() { sed 's/⟦[^⟧]*⟧//g'; }

grep -q 'created skill release-notes' "$EVIDENCE/journal.txt" || { echo "the teaching run never wrote the skill"; exit 1; }
grep -q '"author": "agent"' "$CHOME/skills/.usage.json" || { echo "the skill is not marked as the agent's"; exit 1; }
mems=$(( $(grep -c '^§$' "$CHOME/memory/USER.md" || true) + 1 ))  # entries are split by § lines
[ "$mems" = 2 ] || { echo "expected 2 memories in USER.md, found $mems"; exit 1; }
learned="◆ 1 skill learned · $mems things remembered · new: release-notes"

claim=$(sec claim | strip)
echo "$claim" | grep -q '◆ lean · fast · learns as it goes' || { echo "the claim never showed first"; exit 1; }
turned=$(sec turned | strip)
echo "$turned" | grep -qF "$learned" || { echo "the tagline never turned into: $learned"; exit 1; }
echo "$turned" | grep -q 'learns as it goes' && { echo "the claim is still there after the turn"; exit 1; }
echo "$turned" | grep -q 'Fridays' && { echo "a memory's text reached the splash"; exit 1; }

mid=""
for n in $(seq 1 6); do
  s=$(sec "t-$n" | strip)
  tag=$(echo "$s" | grep '◆\|lean\|learned' | grep -v 'ask construct' | head -1)
  if ! echo "$tag" | grep -q 'learns as it goes' && ! echo "$tag" | grep -qF "$learned"; then mid="t-$n"; break; fi
done
[ -n "$mid" ] || { echo "no snap caught the tagline mid-turn"; exit 1; }
echo "ok: the claim showed, turned ($mid caught it mid-decode) into '$learned', counted from the real stores; no memory text on screen"
