#!/usr/bin/env bash
set -euo pipefail
cat > "$CHOME/config.toml" <<'TOML'
[learn]
enabled = false
[tools]
initial = ["wakes"]
TOML
