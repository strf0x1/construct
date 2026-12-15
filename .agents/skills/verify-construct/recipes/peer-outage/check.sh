# The hub reports the recovered managed listener and the peer ran one turn per
# prompt across the outage; the screen showed the cached and waiting states.
set -e
root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
bin=$root/target/debug/construct
scratch=$(dirname "$WORK")
status=$(HOME="$scratch/user-home" PATH="$scratch/bin:/usr/bin:/bin" CONSTRUCT_HOME="$CHOME" \
  "$bin" hub status --json)
printf '%s' "$status" >"$EVIDENCE/hub-status.json"
python3 - "$EVIDENCE/hub-status.json" <<'PY'
import json, sys
s = json.load(open(sys.argv[1]))
assert s["running"] is True and s["state"] == "listening", s
assert s["mode"] == "managed", s
assert s["intended_listen"].startswith("tailscale:"), s
assert s["bound_listen"].startswith("ws://127.0.0.1:"), s
assert s["route"] == "provider_ready", s
assert isinstance(s["last_failure"], str) and "Tailscale" in s["last_failure"], s
assert s["last_transition"]["state"] == "listening", s
peer = next(p for p in s["peers"] if p["id"] == "old-pc")
assert peer["state"] == "pinned" and peer["online"] is True, peer
assert peer["connectivity"] == "connected", peer
PY
grep -q '"state": "waiting_provider"' "$EVIDENCE/transcript.txt" \
  || grep -q "hub waiting for provider" "$EVIDENCE/transcript.txt" \
  || { echo "the waiting-provider state was not shown"; exit 1; }
grep -q "old-pc cached" "$EVIDENCE/transcript.txt" \
  || { echo "the cached peer row was not shown"; exit 1; }
grep -q "hub stopped" "$EVIDENCE/transcript.txt" \
  || { echo "the stopped hub state was not shown"; exit 1; }
j=$(ls "$scratch"/peer-home/projects/*/journal.sqlite 2>/dev/null | head -1)
[ -n "$j" ] || { echo "no peer journal"; exit 1; }
submitted=$(sqlite3 "$j" "select count(*) from events where type = 'submitted'")
turn_ends=$(sqlite3 "$j" "select count(*) from events where type = 'turn_end'")
[ "$submitted" -ge 2 ] && [ "$turn_ends" -ge 2 ] || {
  echo "expected two submitted prompts and two finished turns, got $submitted and $turn_ends"
  exit 1
}
requests=$(wc -l <"$scratch/peer-mock/log.jsonl" | tr -d ' ')
[ "$requests" -eq 2 ] || { echo "expected 2 peer model calls, got $requests"; exit 1; }
cat "$scratch/hub-managed.log" >"$EVIDENCE/hub-managed.log" 2>/dev/null || true
cp "$scratch/watch.log" "$EVIDENCE/watch.log" 2>/dev/null || true
echo "ok: hub stopped to cached, /peer start waited for provider, listener recovered and old-pc reattached its session with 2 turns"
