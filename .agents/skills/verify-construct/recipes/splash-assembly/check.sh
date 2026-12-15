# Assembly's dots started loose and converged on the wordmark, the tagline
# decoded in, and the splash settled whole.
set -e
sec() { sed -n "/^--- snap $1 @/,/^---\$/p" "$EVIDENCE/transcript.txt" | grep -v '^--- snap'; }
strip() { sed 's/⟦[^⟧]*⟧//g'; }
row0='⣴⠟⠛⠛⠛ ⣴⠟⠛⠻⣦ ⣿⣦⡀ ⣿ ⣴⠛⠛⠛⠛ ⠛⠻⣿⠟⠛ ⣾⠟⠛⠻⣦ ⣿   ⣿ ⣴⠟⠛⠛⠛ ⠛⠻⣿⠟⠛'

ff=$(grep 'first frame' "$CHOME/trace.log" | head -1 | grep -Eo '[0-9]+\.[0-9]+' | head -1)
[ -n "$ff" ] || { echo "no first-frame milestone in trace.log"; exit 1; }
awk -v ms="$ff" 'BEGIN { exit !(ms < 100) }' || { echo "first frame at ${ff}ms, over 100ms"; exit 1; }
echo "first frame at ${ff}ms (trace.log)"

settled=$(sec settled | strip)
echo "$settled" | grep -qF "$row0" || { echo "the settled dot-matrix wordmark is not whole"; exit 1; }
echo "$settled" | grep -q 'lean · fast · learns as it goes' || { echo "the tagline never decoded"; exit 1; }
echo "$settled" | grep -q 'enter send' || { echo "the hints never came in"; exit 1; }

loose=""
for n in 1 2 3; do
  s=$(sec "s-$n" | strip)
  if ! echo "$s" | grep -qF "$row0" && echo "$s" | grep -q '[⠁-⣿]'; then loose="s-$n"; break; fi
done
[ -n "$loose" ] || { echo "no snap caught dots loose before the word formed"; exit 1; }
echo "ok: dots loose in $loose, converged on the whole wordmark, tagline decoded, hints in"
