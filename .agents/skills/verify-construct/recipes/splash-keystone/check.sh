# Keystone fell into place (above its rest, then dust under it), settled
# whole, and when the first message replaced the splash the blade cut it,
# the halves came apart over the turn and nothing of it was left.
set -e
sec() { sed -n "/^--- snap $1 @/,/^---\$/p" "$EVIDENCE/transcript.txt" | grep -v '^--- snap'; }
strip() { sed 's/⟦[^⟧]*⟧//g'; }
row0='▄▀▀▀▀ ▄▀▀▀▄ █▄  █ ▄▀▀▀▀ ▀▀█▀▀ █▀▀▀▄ █   █ ▄▀▀▀▀ ▀▀█▀▀'

ff=$(grep 'first frame' "$CHOME/trace.log" | head -1 | grep -Eo '[0-9]+\.[0-9]+' | head -1)
[ -n "$ff" ] || { echo "no first-frame milestone in trace.log"; exit 1; }
awk -v ms="$ff" 'BEGIN { exit !(ms < 100) }' || { echo "first frame at ${ff}ms, over 100ms"; exit 1; }
echo "first frame at ${ff}ms (trace.log)"

settled=$(sec settled | strip)
rest=$(echo "$settled" | grep -nF "$row0" | head -1 | cut -d: -f1)
[ -n "$rest" ] || { echo "the settled keystone wordmark is not whole"; exit 1; }
echo "$settled" | grep -q 'enter send' || { echo "the hints never came in"; exit 1; }
echo "$settled" | grep -Eq 'model +openrouter/free' || { echo "the splash does not show the model"; exit 1; }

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

x1=$(sec x-1 | strip); x2=$(sec x-2 | strip)
echo "$x1$x2" | grep -q 'hello' || { echo "the message was not on screen during the exit"; exit 1; }
echo "$x1$x2" | grep -q '╱' || { echo "no blade in the exit"; exit 1; }
echo "$x2" | grep -q '[▀▄█]' || { echo "the halves were gone too soon"; exit 1; }
echo "$x2" | grep -qF "$row0" && { echo "the logo was still whole after the cut"; exit 1; }

after=$(sec after | strip)
echo "$after" | grep -q 'the splash made way' || { echo "the reply never showed"; exit 1; }
echo "$after" | grep -q '[▀▄█╱]' && { echo "the logo left something behind"; exit 1; }
grep -q 'hello' "$EVIDENCE/journal.txt" || { echo "the journal has no message"; exit 1; }
echo "ok: keystone fell ($high), dust on landing ($dust), settled whole; the blade cut it as 'hello' went in, the halves parted and nothing was left; journal has the message"
