# Stop what setup.sh started: both peers, the hub mock and the hub.
scratch=$(dirname "$WORK")
cp "$scratch/hub.log" "$scratch/hub-peer.log" "$scratch/local-peer.log" "$EVIDENCE/" 2>/dev/null
for p in hub-peer.pid local-peer.pid hub-mock/pid hub.pid; do
  [ -f "$scratch/$p" ] && kill "$(cat "$scratch/$p")" 2>/dev/null
done
true
