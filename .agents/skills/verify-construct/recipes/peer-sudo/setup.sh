#!/usr/bin/env bash
# A real hub in the TUI's home with its pairing window open, and a real peer
# (its own home, work dir and scripted model) waiting for approval as old-pc.
# The peer's model runs a host sudo, so its prompt reaches the hub's TUI.
set -e
root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
bin=$root/target/debug/construct
scratch=$(dirname "$WORK")
mkdir -p "$scratch/peer-home" "$scratch/peer-work"
cat >"$OUTSIDE/fake-sudo" <<EOF
#!/bin/sh
has_s=no
has_k=no
prompt=""
target_user="root"
while [ \$# -gt 0 ]; do
    case "\$1" in
        -S) has_s=yes; shift ;;
        -k) has_k=yes; shift ;;
        -p) prompt="\$2"; shift 2 ;;
        -u) target_user="\$2"; shift 2 ;;
        -g) shift 2 ;;
        -H|-E|-P) shift ;;
        --) shift; break ;;
        *) break ;;
    esac
done
printf '%s' "\$prompt" >&2
IFS= read -r pw
if [ "\$pw" != "pw42" ]; then
    printf 'AUTH=fail HAS_S=%s HAS_K=%s USER=%s\n' "\$has_s" "\$has_k" "\$target_user" >> "$OUTSIDE/sudo.log"
    printf 'Sorry, try again.\n%ssudo: 1 incorrect password attempt\n' "\$prompt" >&2
    exit 1
fi
printf 'AUTH=ok HAS_S=%s HAS_K=%s USER=%s\n' "\$has_s" "\$has_k" "\$target_user" >> "$OUTSIDE/sudo.log"
printf 'sudo-verified user=%s echoed=%s\n' "\$target_user" "\$pw"
EOF
chmod +x "$OUTSIDE/fake-sudo"
port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
CONSTRUCT_HOME=$CHOME "$root/target/debug/construct-dev" lifeline -- "$bin" hub --listen "127.0.0.1:$port" >"$scratch/hub.log" 2>&1 &
echo $! >"$scratch/hub.pid"
for _ in $(seq 100); do
  CONSTRUCT_HOME=$CHOME "$bin" hub status --json 2>/dev/null | grep -q '"running": true' && break
  sleep 0.05
done
CONSTRUCT_HOME=$CHOME "$bin" hub pair --for 10m >/dev/null
key=$(CONSTRUCT_HOME=$CHOME "$bin" hub key)
printf '{"steps":[{"call":"bash","args":{"command":"sudo ok"}},{"text":"peer sudo done"}]}\n' >"$scratch/peer-model.json"
pport=$("$root/scripts/mock.sh" "$scratch/peer-mock" "$scratch/peer-model.json" --dump "$scratch/peer-requests")
printf '[learn]\nenabled = false\n[github]\nmode = "off"\n' >"$scratch/peer-home/config.toml"
(cd "$scratch/peer-work" && CONSTRUCT_HOME="$scratch/peer-home" CONSTRUCT_BASE_URL="http://127.0.0.1:$pport/v1" \
  CONSTRUCT_SUDO_BIN="$OUTSIDE/fake-sudo" OPENAI_API_KEY=x CONSTRUCT_MODEL= OPENROUTER_API_KEY= TYPESAFE_API_KEY= \
  exec "$root/target/debug/construct-dev" lifeline -- "$bin" peer --url "ws://127.0.0.1:$port" --hub-key "$key" --id old-pc >"$scratch/peer.log" 2>&1 &
  echo $! >"$scratch/peer.pid")
for _ in $(seq 200); do grep -q "waiting for approval" "$scratch/peer.log" 2>/dev/null && break; sleep 0.05; done
grep -q "waiting for approval" "$scratch/peer.log" || { cat "$scratch/peer.log" "$scratch/hub.log"; exit 1; }
