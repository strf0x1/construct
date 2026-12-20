# A real hub with a catalog (`small`, `fast`) and two joined peers:
# - hub-pc (`llm = "hub"`, `model = "big"`): proxied through the hub's mock
# - local-pc (`llm = "local"`, `model = "big"`): calls its own endpoint
set -e
root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
bin=$root/target/debug/construct
scratch=$(dirname "$WORK")
mkdir -p "$scratch/hub-peer-home" "$scratch/hub-peer-work" "$scratch/local-peer-home" "$scratch/local-peer-work" "$EVIDENCE/hub-requests"

cat >"$CHOME/config.toml" <<'TOML'
model = "hub-model"

[learn]
enabled = false

[models.small]
label = "Small — fast override"
context_window = 200000

[models.fast]
label = "Fast — secondary"
context_window = 128000
TOML

printf '{"steps":[{"text":"peer-override-reply"},{"text":"peer-cleared-reply"}]}\n' >"$scratch/hub-model.json"
hport=$("$root/scripts/mock.sh" "$scratch/hub-mock" "$scratch/hub-model.json" --dump "$EVIDENCE/hub-requests")
port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
env -u CONSTRUCT_MODEL -u OPENROUTER_API_KEY -u TYPESAFE_API_KEY \
  CONSTRUCT_HOME="$CHOME" CONSTRUCT_BASE_URL="http://127.0.0.1:$hport/v1" OPENAI_API_KEY=hub-key \
  "$root/target/debug/construct-dev" lifeline -- "$bin" hub --listen "127.0.0.1:$port" >"$scratch/hub.log" 2>&1 &
echo $! >"$scratch/hub.pid"
for _ in $(seq 100); do
  CONSTRUCT_HOME=$CHOME "$bin" hub status --json 2>/dev/null | grep -q '"running": true' && break
  sleep 0.05
done

# Join hub-pc (llm = "hub", no API key, dead local endpoint).
inv_hub=$(CONSTRUCT_HOME=$CHOME "$bin" hub invite hub-pc --json)
tok_hub=$(printf '%s' "$inv_hub" | python3 -c 'import json,sys; print(json.load(sys.stdin)["token"])')
key=$(printf '%s' "$inv_hub" | python3 -c 'import json,sys; print(json.load(sys.stdin)["key"])')
printf 'llm = "hub"\nmodel = "big"\n[learn]\nenabled = false\n' >"$scratch/hub-peer-home/config.toml"
(cd "$scratch/hub-peer-work" && exec env -u CONSTRUCT_MODEL -u OPENAI_API_KEY -u OPENROUTER_API_KEY -u TYPESAFE_API_KEY \
  CONSTRUCT_HOME="$scratch/hub-peer-home" CONSTRUCT_BASE_URL="http://127.0.0.1:9/v1" CONSTRUCT_JOIN="$tok_hub" \
  "$root/target/debug/construct-dev" lifeline -- "$bin" peer --url "ws://127.0.0.1:$port" --hub-key "$key" --id hub-pc >"$scratch/hub-peer.log" 2>&1 &
  echo $! >"$scratch/hub-peer.pid")
for _ in $(seq 200); do grep -q "joined the hub as hub-pc" "$scratch/hub-peer.log" 2>/dev/null && break; sleep 0.05; done
grep -q "joined the hub as hub-pc" "$scratch/hub-peer.log" || { cat "$scratch/hub-peer.log" "$scratch/hub.log"; exit 1; }

# Join local-pc (llm = "local").
inv_loc=$(CONSTRUCT_HOME=$CHOME "$bin" hub invite local-pc --json)
tok_loc=$(printf '%s' "$inv_loc" | python3 -c 'import json,sys; print(json.load(sys.stdin)["token"])')
printf 'llm = "local"\nmodel = "big"\n[learn]\nenabled = false\n' >"$scratch/local-peer-home/config.toml"
(cd "$scratch/local-peer-work" && exec env -u CONSTRUCT_MODEL -u OPENROUTER_API_KEY -u TYPESAFE_API_KEY \
  CONSTRUCT_HOME="$scratch/local-peer-home" CONSTRUCT_BASE_URL="http://127.0.0.1:9/v1" \
  CONSTRUCT_JOIN="$tok_loc" OPENAI_API_KEY=local-key \
  "$root/target/debug/construct-dev" lifeline -- "$bin" peer --url "ws://127.0.0.1:$port" --hub-key "$key" --id local-pc >"$scratch/local-peer.log" 2>&1 &
  echo $! >"$scratch/local-peer.pid")
for _ in $(seq 200); do grep -q "joined the hub as local-pc" "$scratch/local-peer.log" 2>/dev/null && break; sleep 0.05; done
grep -q "joined the hub as local-pc" "$scratch/local-peer.log" || { cat "$scratch/local-peer.log" "$scratch/hub.log"; exit 1; }
