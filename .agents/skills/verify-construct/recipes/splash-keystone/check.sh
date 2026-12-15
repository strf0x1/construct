# Keystone fell into place (above its rest, then dust under it) and landed
# whole; then the blade cut it, the halves came apart and flickered out, and
# the splash rested without it, nothing else moved or painted over. The
# first message then replaced the splash with nothing of the logo left.
set -e
sec() { sed -n "/^--- snap $1 @/,/^---\$/p" "$EVIDENCE/transcript.txt" | grep -v '^--- snap'; }
strip() { sed 's/⟦[^⟧]*⟧//g'; }
row0='▄▀▀▀▀ ▄▀▀▀▄ █▄  █ ▄▀▀▀▀ ▀▀█▀▀ █▀▀▀▄ █   █ ▄▀▀▀▀ ▀▀█▀▀'
claim='learns as it goes'

ff=$(grep 'first frame' "$CHOME/trace.log" | head -1 | grep -Eo '[0-9]+\.[0-9]+' | head -1)
[ -n "$ff" ] || { echo "no first-frame milestone in trace.log"; exit 1; }
awk -v ms="$ff" 'BEGIN { exit !(ms < 100) }' || { echo "first frame at ${ff}ms, over 100ms"; exit 1; }
echo "first frame at ${ff}ms (trace.log)"

landed=$(sec landed | strip)
rest=$(echo "$landed" | grep -nF "$row0" | head -1 | cut -d: -f1)
[ -n "$rest" ] || { echo "the landed keystone wordmark is not whole"; exit 1; }
tag=$(echo "$landed" | grep -nF "$claim" | head -1 | cut -d: -f1)
[ -n "$tag" ] || { echo "the tagline was not in by the time the logo landed"; exit 1; }

high=""; dust=""
for n in $(seq 1 12); do
  s=$(sec "s-$n" | strip)
  at=$(echo "$s" | grep -nF "$row0" | head -1 | cut -d: -f1)
  { [ -z "$at" ] || [ "$at" -lt "$rest" ]; } && [ -z "$high" ] && high="s-$n"
  echo "$s" | sed -n "$((rest + 3))p" | grep -q '[⠁-⣿]' && dust="s-$n"
done
[ -n "$high" ] || { echo "no snap caught the logo above where it rests"; exit 1; }
[ -n "$dust" ] || { echo "no snap caught dust under the logo as it landed"; exit 1; }
echo "caught falling in $high, dust in $dust"

blade=""; pieces=""
for n in 1 2 3 4; do
  s=$(sec "x-$n" | strip)
  echo "$s" | grep -q '╱' && [ -z "$blade" ] && blade="x-$n"
  if echo "$s" | grep -q '[▀▄█]' && ! echo "$s" | grep -qF "$row0"; then pieces="x-$n"; fi
done
[ -n "$blade" ] || { echo "no snap caught the blade"; exit 1; }
[ -n "$pieces" ] || { echo "no snap caught the logo in pieces"; exit 1; }
echo "blade in $blade, halves parting in $pieces"

r=$(sec rest | strip)
echo "$r" | grep -q '[▀▄█╱]' && { echo "the logo left something behind on the splash"; exit 1; }
[ "$(echo "$r" | grep -nF "$claim" | head -1 | cut -d: -f1)" = "$tag" ] || { echo "the tagline moved when the logo went"; exit 1; }
echo "$r" | grep -q 'enter send' || { echo "the hints are gone"; exit 1; }
echo "$r" | grep -Eq 'model +openrouter/free' || { echo "the splash does not show the model"; exit 1; }

after=$(sec after | strip)
echo "$after" | grep -q 'hello' || { echo "the message is not on screen"; exit 1; }
echo "$after" | grep -q 'the splash made way' || { echo "the reply never showed"; exit 1; }
echo "$after" | grep -q '[▀▄█╱]' && { echo "something of the logo came back over the turn"; exit 1; }
grep -q 'hello' "$EVIDENCE/journal.txt" || { echo "the journal has no message"; exit 1; }
echo "ok: keystone fell ($high), dust on landing ($dust), landed whole; the blade cut it ($blade), the halves parted ($pieces) and the splash rested without it, tagline and hints in place; the message replaced it cleanly; journal has the message"
