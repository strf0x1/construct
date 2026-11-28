# The hub saw both lanes; opening the failed lane in the TUI cleared its
# error flag at the hub; answering in the popup let the alert lane's read run
# once on the peer, in the session the wake started.
set -e
scratch=$(dirname "$WORK")
root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
bin=$root/target/debug/construct
for _ in $(seq 100); do
  after=$(CONSTRUCT_HOME=$CHOME "$bin" hub sessions old-pc --json)
  printf '%s' "$after" | grep -q '"attention"' || break
  sleep 0.1
done
printf '%s\n' "$after" >"$EVIDENCE/lanes-after.json"
n=$(printf '%s' "$after" | python3 -c 'import json,sys; print(len(json.load(sys.stdin)["lanes"]))')
[ "$n" = 2 ] || { echo "expected 2 lanes, the hub shows $n"; echo "$after"; exit 1; }
printf '%s' "$after" | grep -q '"attention"' \
  && { echo "a lane still needs attention after it was opened and answered"; echo "$after"; exit 1; }
j=$(ls "$scratch"/peer-home/projects/*/journal.sqlite)
sqlite3 "$j" "select payload from events where type = 'tool_end'" | grep -q '"ok":true.*disk at 99%' \
  || { echo "the alert lane's read did not run"; sqlite3 "$j" "select type, payload from events"; exit 1; }
[ "$(sqlite3 "$j" "select count(*) from events where type = 'tool_end'")" = 1 ] \
  || { echo "the read ran more than once"; exit 1; }
wakes=$(sqlite3 "$j" "select count(distinct session_id) from events where type = 'head' and payload like '%\"kind\":\"wake\"%'")
[ "$wakes" = 2 ] || { echo "expected two wake sessions on the peer, found $wakes"; exit 1; }
echo "ok: 2 wake lanes at the hub, none needing attention after the TUI opened one and answered the other; the alert's read ran once"
