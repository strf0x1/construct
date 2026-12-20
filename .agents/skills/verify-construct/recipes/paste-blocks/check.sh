# The composer showed distinct numbered color blocks while the request carried
# both full pastes numbered in prompt order.
set -e
plain=$(sed 's/⟦[^⟧]*⟧//g' "$EVIDENCE/transcript.txt")
grep -q "Please review this: #1 and then this: #2 and summarize." <<<"$plain" || { echo "composer did not show the numbered blocks inline"; exit 1; }
grep -q "▌ #1 pasted text · 8 lines" <<<"$plain" || { echo "attachment row #1 missing"; exit 1; }
grep -q "▌ #2 pasted text · 6 lines" <<<"$plain" || { echo "attachment row #2 missing"; exit 1; }
if grep -q "first pasted line" <<<"$plain"; then echo "pasted body spilled onto the screen"; exit 1; fi
req=$(ls "$EVIDENCE"/requests/req-*.json | head -1)
python3 - "$req" <<'PY'
import json, sys
req = json.load(open(sys.argv[1]))
user = [m for m in req["messages"] if m["role"] == "user"][-1]["content"]
if not isinstance(user, str):
    user = "\n".join(p.get("text", "") for p in user if p.get("type") == "text")
a1 = user.index("[Attachment #1: pasted text]")
e1 = user.index("[/Attachment #1]")
a2 = user.index("[Attachment #2: pasted text]")
e2 = user.index("[/Attachment #2]")
assert a1 < user.index("first pasted line") < user.index("eighth pasted line") < e1, "block #1 content not between its tags"
assert e1 < user.index("and then this:") < a2, "block #2 did not follow the typed middle text"
assert a2 < user.index("second block line one") < user.index("second block line six") < e2, "block #2 content not between its tags"
assert e2 < user.index("and summarize."), "typed suffix did not follow block #2"
assert "(#1)" not in user and "(#2)" not in user, "old chip labels leaked"
print("ok: two numbered pasted blocks shown as color blocks and sent in prompt order")
PY
