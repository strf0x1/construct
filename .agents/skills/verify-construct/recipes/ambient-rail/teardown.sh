scratch=$(dirname "$WORK")
[ -f "$scratch/watch.pid" ] && kill "$(cat "$scratch/watch.pid")" 2>/dev/null || true
