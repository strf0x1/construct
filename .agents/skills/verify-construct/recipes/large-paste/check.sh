# The large prompt is wrapped in a cap of three content rows with a counter,
# cursor movement brings its start and end into view, and the field plus the
# status line still fit an eight-row terminal.
set -e
snap() { sed -n "/^--- snap $1 @/,/^---$/p" "$EVIDENCE/transcript.txt"; }
pasted=$(snap pasted)
echo "$pasted" | grep -q 'wheel to scroll' || { echo "no viewport indicator for the large prompt"; cat "$EVIDENCE/transcript.txt"; exit 1; }
echo "$pasted" | grep -q 'z200' || { echo "the newest pasted text is not visible"; exit 1; }
if echo "$pasted" | grep -q 'z001'; then echo "the composer did not scroll to the end"; exit 1; fi
rows=$(echo "$pasted" | grep -c 'z')
[ "$rows" -le 3 ] || { echo "the composer shows $rows content rows, not a bounded viewport"; exit 1; }
head=$(snap head)
echo "$head" | grep -q '› z001' || { echo "ctrl-a did not bring the start of the prompt into view"; exit 1; }
short=$(snap short)
echo "$short" | grep -q 'openrouter/free' || { echo "the status line overflowed a short terminal"; exit 1; }
echo "$short" | grep -q 'wheel to scroll' || { echo "the viewport indicator vanished on a short terminal"; exit 1; }
echo "ok: the large prompt stays in a bounded, scrollable composer and the status line survives a short terminal"
