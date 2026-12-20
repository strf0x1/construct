# A managed hub (fake service manager + Tailscale provider), a real pinned
# peer old-pc with its own scripted model, and a watcher that stops the hub
# after the first turn, waits for the TUI to start it again, then makes the
# provider ready so the listener binds and the peer reconnects.
set -e
root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
bin=$root/target/debug/construct
scratch=$(dirname "$WORK")
BIN=$scratch/bin
USERHOME=$scratch/user-home
ph=$scratch/peer-home
mkdir -p "$BIN" "$USERHOME" "$ph" "$scratch/peer-work" "$scratch/peer-mock"
printf '[learn]\nenabled = false\n' >"$CHOME/config.toml"

echo '{"BackendState":"Running","Self":{"TailscaleIPs":["127.0.0.1"]}}' >"$scratch/ready.json"
echo '{"BackendState":"NeedsLogin"}' >"$scratch/needs.json"
cp "$scratch/ready.json" "$USERHOME/provider"

cat >"$BIN/tailscale" <<EOF
#!/bin/sh
cat "$USERHOME/provider"
EOF
cat >"$BIN/launchctl" <<EOF
#!/bin/sh
case "\$1" in
  enable) exit 0;;
  print) test -f "$scratch/loaded";;
  bootstrap|kickstart)
    touch "$scratch/loaded"
    if [ -f "$scratch/hub.pid" ] && kill -0 "\$(cat "$scratch/hub.pid")" 2>/dev/null; then exit 0; fi
    nohup env CONSTRUCT_HOME="$CHOME" HOME="$USERHOME" PATH="$BIN:/usr/bin:/bin" "$bin" hub --managed >>"$scratch/hub-managed.log" 2>&1 &
    echo \$! >"$scratch/hub.pid"
    ;;
  bootout)
    rm -f "$scratch/loaded"
    if [ -f "$scratch/hub.pid" ]; then kill "\$(cat "$scratch/hub.pid")" 2>/dev/null || true; rm -f "$scratch/hub.pid"; fi
    ;;
  *) exit 0;;
esac
EOF
cat >"$BIN/systemctl" <<EOF
#!/bin/sh
# The hub invokes systemctl --user <action> ...; the action is the first non-flag word.
action=""
for a in "\$@"; do case "\$a" in -*) ;; *) action="\$a"; break ;; esac; done
case "\$action" in
  daemon-reload) exit 0;;
  enable)
    touch "$scratch/loaded"
    if [ -f "$scratch/hub.pid" ] && kill -0 "\$(cat "$scratch/hub.pid")" 2>/dev/null; then exit 0; fi
    nohup env CONSTRUCT_HOME="$CHOME" HOME="$USERHOME" PATH="$BIN:/usr/bin:/bin" "$bin" hub --managed >>"$scratch/hub-managed.log" 2>&1 &
    echo \$! >"$scratch/hub.pid"
    ;;
  disable)
    rm -f "$scratch/loaded"
    if [ -f "$scratch/hub.pid" ]; then kill "\$(cat "$scratch/hub.pid")" 2>/dev/null || true; rm -f "$scratch/hub.pid"; fi
    ;;
  *) exit 0;;
esac
EOF
chmod +x "$BIN/tailscale" "$BIN/launchctl" "$BIN/systemctl"

port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
HOME="$USERHOME" XDG_CONFIG_HOME="$USERHOME/.config" PATH="$BIN:/usr/bin:/bin" CONSTRUCT_HOME="$CHOME" \
  "$bin" hub --install --listen "tailscale:$port" >"$scratch/install.log" 2>&1
for _ in $(seq 200); do
  HOME="$USERHOME" PATH="$BIN:/usr/bin:/bin" CONSTRUCT_HOME="$CHOME" \
    "$bin" hub status --json 2>/dev/null | grep -q '"state": "listening"' && break
  sleep 0.05
done
HOME="$USERHOME" PATH="$BIN:/usr/bin:/bin" CONSTRUCT_HOME="$CHOME" \
  "$bin" hub status --json >"$scratch/online.json"
grep -q '"state": "listening"' "$scratch/online.json" || {
  cat "$scratch/online.json" "$scratch/hub-managed.log" "$scratch/install.log"; exit 1
}

inv=$(CONSTRUCT_HOME="$CHOME" "$bin" hub invite old-pc --json)
field() { printf '%s' "$inv" | python3 -c "import json,sys; print(json.load(sys.stdin)['$1'])"; }
printf '{"steps":[{"text":"peer reply one"},{"text":"peer reply two"}]}\n' >"$scratch/peer-model.json"
pport=$("$root/scripts/mock.sh" "$scratch/peer-mock" "$scratch/peer-model.json")
printf '[learn]\nenabled = false\n' >"$ph/config.toml"
(cd "$scratch/peer-work" && CONSTRUCT_HOME="$ph" CONSTRUCT_BASE_URL="http://127.0.0.1:$pport/v1" \
  OPENAI_API_KEY=x CONSTRUCT_MODEL= OPENROUTER_API_KEY= TYPESAFE_API_KEY= CONSTRUCT_JOIN="$(field token)" \
  exec "$root/target/debug/construct-dev" lifeline -- "$bin" peer --url "$(field url)" --hub-key "$(field key)" --id old-pc >"$scratch/peer.log" 2>&1 &
  echo $! >"$scratch/peer.pid")
for _ in $(seq 200); do grep -q "joined the hub as old-pc" "$scratch/peer.log" 2>/dev/null && break; sleep 0.05; done
grep -q "joined the hub as old-pc" "$scratch/peer.log" || { cat "$scratch/peer.log" "$scratch/hub-managed.log"; exit 1; }

cat >"$scratch/watch.sh" <<EOF
#!/bin/sh
# Wait for the first turn to end, then stop the hub like an operator would.
for i in \$(seq 1 400); do
  j=\$(ls "$ph"/projects/*/journal.sqlite 2>/dev/null | head -1)
  if [ -n "\$j" ] && [ "\$(sqlite3 "\$j" "select count(*) from events where type='turn_end'" 2>/dev/null)" -ge 1 ]; then break; fi
  sleep 0.05
done
sleep 0.6
cp "$scratch/needs.json" "$USERHOME/provider"
HOME="$USERHOME" PATH="$BIN:/usr/bin:/bin" CONSTRUCT_HOME="$CHOME" "$bin" hub stop >>"$scratch/watch.log" 2>&1
# Wait for the TUI's explicit /peer start, then let the provider come ready.
for i in \$(seq 1 400); do
  HOME="$USERHOME" PATH="$BIN:/usr/bin:/bin" CONSTRUCT_HOME="$CHOME" "$bin" hub status --json 2>/dev/null | grep -q '"state": "waiting_provider"' && break
  sleep 0.1
done
sleep 3
cp "$scratch/ready.json" "$USERHOME/provider"
EOF
chmod +x "$scratch/watch.sh"
nohup "$scratch/watch.sh" >"$scratch/watch.out" 2>&1 &
echo $! >"$scratch/watch.pid"
