# The program's calls really ran under its call (journal), and the screen
# listed them under the codemode row: running, settled and expanded.
set -e
j=$EVIDENCE/journal.txt
sec() { sed -n "/^--- snap $1 @/,/^---\$/p" "$EVIDENCE/transcript.txt" | grep -v '^--- snap'; }
strip() { sed 's/⟦[^⟧]*⟧//g'; }
parent=$(grep '|tool_start|' "$j" | grep '"codemode"' | sed 's/.*"id":"\([^"]*\)".*/\1/' | head -1)
[ -n "$parent" ] || { echo "no codemode tool_start in the journal"; exit 1; }
n=$(grep '|child_tool|' "$j" | grep -c "\"parent\":\"$parent\"")
[ "$n" = 8 ] || { echo "expected 8 child_tool rows under $parent, got $n"; exit 1; }
grep '|child_tool|' "$j" | grep '"name":"bash"' | grep -q 'slow-done' || { echo "the slow command did not run"; exit 1; }
grep '|child_tool|' "$j" | grep 'missing.txt' | grep -q '"ok":false' || { echo "the missing read did not fail"; exit 1; }

running=$(sec running | strip)
echo "$running" | grep -q '├ ✓ read a.txt' || { echo "running: no settled read a.txt child"; exit 1; }
echo "$running" | grep -q '├ ✗ read missing.txt' || { echo "running: no failed read missing.txt child"; exit 1; }
last=$(echo "$running" | grep '└ ')
echo "$last" | grep -q 'bash sleep 1.5' || { echo "running: bash is not the last child: $last"; exit 1; }
if echo "$last" | grep -q -e '✓' -e '✗'; then echo "running: bash already settled: $last"; exit 1; fi

settled=$(sec settled)
echo "$settled" | grep -q '┆ 2 earlier calls (ctrl+o)' || { echo "settled: no count of the 2 earlier calls"; exit 1; }
echo "$settled" | grep -q '└ ✓ read g.txt' || { echo "settled: g.txt is not the last child"; exit 1; }
if echo "$settled" | grep -q 'read a.txt'; then echo "settled: the earliest call should be collapsed"; exit 1; fi

expanded=$(sec expanded)
for f in a.txt missing.txt c.txt g.txt; do
  echo "$expanded" | grep -q "read $f" || { echo "expanded: read $f not listed"; exit 1; }
done
if echo "$expanded" | grep -q 'earlier call'; then echo "expanded: still collapsed"; exit 1; fi
echo "ok: 8 child calls journaled under codemode; listed under its row while running (✓, ✗, spinner), collapsed to 6 with a count when settled, all 8 with ctrl+o"
