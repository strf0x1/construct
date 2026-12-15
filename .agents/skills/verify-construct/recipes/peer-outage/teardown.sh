# Stop what setup.sh started: the watcher, peer, its model and the managed hub.
scratch=$(dirname "$WORK")
for p in watch.pid peer.pid peer-mock/pid hub.pid; do
  [ -f "$scratch/$p" ] && kill "$(cat "$scratch/$p")" 2>/dev/null || true
done
cp "$scratch/hub-managed.log" "$scratch/peer.log" "$scratch/watch.log" "$EVIDENCE/" 2>/dev/null || true
true
