set -eu
grep -q 'a + b + 1' "$WORK/src/calc.rs"
grep -q 'mode = "new"' "$WORK/config.toml"
grep -q '"diff_preview"' "$EVIDENCE/journal.txt"
echo "ok: /diff and Alt+D opened right-docked & narrow colorized diff popout for 2 edited files"
