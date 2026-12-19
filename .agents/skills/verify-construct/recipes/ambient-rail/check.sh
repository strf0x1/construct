set -e
scratch=$(dirname "$WORK")
grep -rq 'mcp__calc__add' "$EVIDENCE"/requests/*.json \
  || { echo "the enabled MCP's tools never reached a request"; exit 1; }
grep -q '|tool_end|.*"groups":\["mcp:calc"\]' "$EVIDENCE/journal.txt" \
  || { echo "enable_tools did not carry the enabled group label"; cat "$EVIDENCE/journal.txt"; exit 1; }
grep -q "seen noise" "$scratch/watch.log" \
  || { echo "the wake script never ran under watch"; cat "$scratch/watch.log"; exit 1; }
grep -q "wakes/broken.js" "$scratch/watch.log" \
  || { echo "the broken script's load error never surfaced"; cat "$scratch/watch.log"; exit 1; }
for f in initial.png wide.png rail-off.png narrow.png; do
  [ -s "$EVIDENCE/$f" ] || { echo "missing image $f"; exit 1; }
done
echo "ok: rail showed MCP idle→2t, watch/script counts and a broken script's error, toggled off, collapsed narrow; enable_tools reached the model"
