#!/usr/bin/env bash
set -euo pipefail
cat > "$CHOME/config.toml" <<'TOML'
[router]
mode = "local"
[learn]
enabled = false
[tools.codemode]
mode = "on"
TOML
for f in a c d e f g; do echo "$f-text" > "$WORK/$f.txt"; done
