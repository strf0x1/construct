#!/usr/bin/env bash
# A home that has learned something, the way a session learns it: a real
# `construct run` against its own scripted model saves two memories and
# writes a skill through the memory and skill_manage tools. That endpoint is
# stopped before the drive starts.
set -euo pipefail
root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
cat > "$CHOME/config.toml" <<'TOML'
[learn]
enabled = false
TOML
cat > "$OUTSIDE/teach.json" <<'JSON'
{"steps":[
  {"call":"memory","args":{"target":"user","operations":[
    {"action":"add","content":"Likes short answers"},
    {"action":"add","content":"Releases on Fridays"}]}},
  {"call":"skill_manage","args":{"action":"create","name":"release-notes",
    "content":"---\nname: release-notes\ndescription: Writing release notes from the changelog\n---\n\n1. Read CHANGELOG.md\n"}},
  {"text":"noted"}]}
JSON
port=$("$root/scripts/mock.sh" "$OUTSIDE/teach" "$OUTSIDE/teach.json")
trap 'kill "$(cat "$OUTSIDE/teach/pid")" 2>/dev/null || true' EXIT
(cd "$WORK" && env -u CONSTRUCT_MODEL -u OPENROUTER_API_KEY -u TYPESAFE_API_KEY CONSTRUCT_HOME="$CHOME" \
  CONSTRUCT_BASE_URL="http://127.0.0.1:$port/v1" OPENAI_API_KEY=x \
  "$root/target/debug/construct" run --no-learn "remember how I release") >"$EVIDENCE/teach.out" 2>&1
