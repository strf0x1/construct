# The cube turned in as a wireframe (cyan edges), set down and filled solid
# beside the keystone wordmark, and the tagline typed out behind a caret.
set -e
sec() { sed -n "/^--- snap $1 @/,/^---\$/p" "$EVIDENCE/transcript.txt" | grep -v '^--- snap'; }
strip() { sed 's/⟦[^⟧]*⟧//g'; }
word0='▄▀▀▀▀ ▄▀▀▀▄ █▄  █ ▄▀▀▀▀ ▀▀█▀▀ █▀▀▀▄ █   █ ▄▀▀▀▀ ▀▀█▀▀'

ff=$(grep 'first frame' "$CHOME/trace.log" | head -1 | grep -Eo '[0-9]+\.[0-9]+' | head -1)
[ -n "$ff" ] || { echo "no first-frame milestone in trace.log"; exit 1; }
awk -v ms="$ff" 'BEGIN { exit !(ms < 100) }' || { echo "first frame at ${ff}ms, over 100ms"; exit 1; }
echo "first frame at ${ff}ms (trace.log)"

settled=$(sec settled | strip)
echo "$settled" | grep -F "$word0" | grep -q '[⠁-⣿].*▄▀▀▀▀' || { echo "the settled lockup lacks the cube beside the wordmark"; exit 1; }
echo "$settled" | grep -q 'lean · fast · learns as it goes' || { echo "the tagline never typed out"; exit 1; }
echo "$settled" | grep -q 'enter send' || { echo "the hints never came in"; exit 1; }

wire=""; caret=""
for n in 1 2 3 4 5; do
  sec "s-$n" | grep -q 'fg=#9ed8ff⟧[⠁-⣿]' && [ -z "$wire" ] && wire="s-$n"
  sec "s-$n" | strip | grep -q '◆ .*▍' && caret="s-$n"
done
[ -n "$wire" ] || { echo "no snap caught the cyan wireframe"; exit 1; }
[ -n "$caret" ] || { echo "no snap caught the typing caret"; exit 1; }
echo "ok: wireframe in $wire, caret typing in $caret, settled into the lockup with the tagline and hints"
