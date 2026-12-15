# Stop the box endpoint setup.sh started (drive.sh's cleanup only knows its own).
scratch=$(dirname "$WORK")
[ -f "$scratch/box/pid" ] && kill "$(cat "$scratch/box/pid")" 2>/dev/null || true