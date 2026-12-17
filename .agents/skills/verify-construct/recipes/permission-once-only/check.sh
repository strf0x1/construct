# The rerun after "once" really installed, the one access row is a once
# write, and nothing was saved to config.toml.
set -e
last="$(ls "$EVIDENCE"/requests/*.json | tail -1)"
grep -q 'Pouring pipx' "$last" || { echo "the rerun did not install"; exit 1; }
[ -f "$OUTSIDE/homebrew/Cellar/pipx/INSTALL_RECEIPT" ] || { echo "no receipt under the prefix"; exit 1; }
rows="$(grep '|access|' "$EVIDENCE/journal.txt")"
[ "$(printf '%s\n' "$rows" | wc -l | tr -d ' ')" = 1 ] || { echo "expected one access row: $rows"; exit 1; }
printf '%s' "$rows" | grep -q '"access":"write".*"decision":"once"' || { echo "not a once write: $rows"; exit 1; }
! grep -q allow_write "$CHOME/config.toml" || { echo "a grant was saved"; exit 1; }
echo "ok: once-only write offered; rerun installed; one once write row; nothing saved"
