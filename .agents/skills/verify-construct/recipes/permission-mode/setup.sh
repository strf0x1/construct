#!/usr/bin/env bash
set -euo pipefail
mkdir -p "$OUTSIDE"
printf 'outside readme text\n' > "$OUTSIDE/readme.txt"
