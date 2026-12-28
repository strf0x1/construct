set -e
grep -q '<skill name=' "$EVIDENCE/requests"/req-*.json
grep -q 'skill-creator' "$EVIDENCE/requests"/req-0001.json
grep -q '"name":"skill_manage"' "$EVIDENCE/requests"/req-*.json || grep -q 'skill_manage' "$EVIDENCE/requests.jsonl"
grep -q '|invoke|.*"skill":"skill-creator".*"scope":"built-in"' "$EVIDENCE/journal.txt" || { echo "no built-in invoke row"; cat "$EVIDENCE/journal.txt"; exit 1; }
test -f "$CHOME/skills/demo-checklist/SKILL.md"
grep -q 'name: demo-checklist' "$CHOME/skills/demo-checklist/SKILL.md"
echo "ok: /skill-creator appeared in palette, sent built-in guide, created demo-checklist skill, and journaled invoke"
