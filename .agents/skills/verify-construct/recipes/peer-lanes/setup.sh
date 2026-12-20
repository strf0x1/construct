# A real hub in the TUI's home and a real peer old-pc, joined by invite (no
# popup), whose config has two wakes. Before the TUI starts, `nightly` wakes
# it and its model call fails (an error lane), then `alert` wakes it and its
# model asks to read outside its sandbox (a lane waiting for permission).
set -e
root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
bin=$root/target/debug/construct
scratch=$(dirname "$WORK")
ph=$scratch/peer-home
mkdir -p "$ph" "$scratch/peer-work"
echo "disk at 99%" >"$OUTSIDE/log.txt"
port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
CONSTRUCT_HOME=$CHOME "$root/target/debug/construct-dev" lifeline -- "$bin" hub --listen "127.0.0.1:$port" >"$scratch/hub.log" 2>&1 &
echo $! >"$scratch/hub.pid"
for _ in $(seq 100); do
  CONSTRUCT_HOME=$CHOME "$bin" hub status --json 2>/dev/null | grep -q '"running": true' && break
  sleep 0.05
done
inv=$(CONSTRUCT_HOME=$CHOME "$bin" hub invite old-pc --json)
field() { printf '%s' "$inv" | python3 -c "import json,sys; print(json.load(sys.stdin)['$1'])"; }
printf '{"steps":[{"status":401,"body":"{\\"error\\":{\\"message\\":\\"nightly: key rejected\\"}}"},{"call":"read","args":{"path":"%s"}},{"text":"alert handled"}]}\n' \
  "$OUTSIDE/log.txt" >"$scratch/peer-model.json"
pport=$("$root/scripts/mock.sh" "$scratch/peer-mock" "$scratch/peer-model.json")
cat >"$ph/config.toml" <<TOML
[learn]
enabled = false
[[wakes]]
name = "nightly"
kind = "cli"
session = "dedicated"
prompt = "Run the nightly check."
[[wakes]]
name = "alert"
kind = "cli"
session = "dedicated"
prompt = "Look into the alert."
TOML
# `exec` so $! is the lifeline supervisor itself, not a subshell waiting on it.
(cd "$scratch/peer-work" && exec env CONSTRUCT_HOME="$ph" CONSTRUCT_BASE_URL="http://127.0.0.1:$pport/v1" \
  OPENAI_API_KEY=x CONSTRUCT_MODEL= OPENROUTER_API_KEY= TYPESAFE_API_KEY= CONSTRUCT_JOIN="$(field token)" \
  "$root/target/debug/construct-dev" lifeline -- "$bin" peer --url "$(field url)" --hub-key "$(field key)" --id old-pc >"$scratch/peer.log" 2>&1 &
  echo $! >"$scratch/peer.pid")
for _ in $(seq 200); do grep -q "joined the hub as old-pc" "$scratch/peer.log" 2>/dev/null && break; sleep 0.05; done
grep -q "joined the hub as old-pc" "$scratch/peer.log" || { cat "$scratch/peer.log" "$scratch/hub.log"; exit 1; }
journal() { ls "$ph"/projects/*/journal.sqlite 2>/dev/null | head -1; }
CONSTRUCT_HOME="$ph" "$bin" wake emit nightly --summary "nightly check" >/dev/null
for _ in $(seq 200); do
  j=$(journal); [ -n "$j" ] && [ "$(sqlite3 "$j" "select count(*) from events where type = 'turn_end'")" -ge 1 ] && break
  sleep 0.05
done
CONSTRUCT_HOME="$ph" "$bin" wake emit alert --summary "disk filling" >/dev/null
for _ in $(seq 200); do
  CONSTRUCT_HOME=$CHOME "$bin" hub sessions old-pc --json | grep -q '"attention": "permission"' && break
  sleep 0.05
done
CONSTRUCT_HOME=$CHOME "$bin" hub sessions old-pc --json >"$scratch/lanes-before.json"
grep -q '"attention": "error"' "$scratch/lanes-before.json" && grep -q '"attention": "permission"' "$scratch/lanes-before.json" \
  || { echo "the hub does not show an error lane and a permission lane"; cat "$scratch/lanes-before.json" "$scratch/peer.log"; exit 1; }
