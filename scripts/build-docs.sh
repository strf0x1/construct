#!/usr/bin/env bash
# Build the construct docs and publish them into the Worker's asset directory.
#
# Tested with zensical 0.1.6. uvx resolves that version from PyPI; pin it in
# the command below if a newer release changes the config surface.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
docs="$root/docs-site"

# The site_url carries the /docs/ prefix, so every generated asset link is
# relative and resolves under /docs/ once the output is served from site/docs.
cd "$docs"

# uv lives outside PATH on some machines; fall back to the standard location.
UVX="${UVX:-uvx}"
command -v "$UVX" >/dev/null 2>&1 || UVX="$HOME/.local/bin/uvx"

"$UVX" zensical@0.1.6 build --clean

# Replace the published copy wholesale so deleted pages do not linger.
rm -rf "$root/site/docs"
cp -R "$docs/site" "$root/site/docs"

echo "docs built into site/docs"