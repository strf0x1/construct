# A wide-terminal rail with a configured idle MCP server, an interval wake and
# a wake script counted by a running `construct watch`.
set -e
root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
bin=$root/target/debug/construct
scratch=$(dirname "$WORK")
cat >"$CHOME/config.toml" <<EOF
[learn]
enabled = false
[tools]
initial = ["wakes"]
[[wakes]]
name = "lint-watch"
kind = "timer"
every = "5m"
[[wakes]]
name = "disk"
kind = "cli"
session = "dedicated"
[mcp.calc]
command = "$root/target/debug/construct-dev"
args = ["mcp-fake"]
description = "calculator arithmetic add numbers"
EOF
mkdir -p "$CHOME/scripts/wakes"
cat >"$CHOME/scripts/wakes/gate.js" <<'EOF'
export const wake = { on: ["disk"] };
export function onEvent(event, ctx) {
  ctx.log("seen " + event.summary);
}
EOF
cat >"$CHOME/scripts/wakes/broken.js" <<'EOF'
export function onEvent(event, ctx) {}
EOF
# `exec` so $! is the watch process itself, not a subshell waiting on it.
(cd "$WORK" && CONSTRUCT_HOME="$CHOME" CONSTRUCT_BASE_URL="http://127.0.0.1:9/v1" OPENAI_API_KEY=x \
  exec "$bin" watch >"$scratch/watch.log" 2>&1 &
  echo $! >"$scratch/watch.pid")
for _ in $(seq 200); do
  CONSTRUCT_HOME="$CHOME" "$bin" wake list --json 2>/dev/null | grep -q '"listening": true' && break
  sleep 0.05
done
CONSTRUCT_HOME="$CHOME" "$bin" wake emit disk --summary noise >/dev/null
for _ in $(seq 100); do
  grep -q "seen noise" "$scratch/watch.log" 2>/dev/null && break
  sleep 0.05
done
grep -q "seen noise" "$scratch/watch.log" || { cat "$scratch/watch.log"; exit 1; }
