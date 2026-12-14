set -eu
grep -q 'accent = "lavender"' "$WORK/config.toml"
grep -q 'return "Untitled".into();' "$WORK/view.rs"
test "$(grep -c '|tool_end|.*"diff_preview"' "$EVIDENCE/journal.txt")" = 2
grep -aFq $'\x1b[?1000h' "$EVIDENCE/raw.log"
grep -aFq $'\x1b[?1000l' "$EVIDENCE/raw.log"
echo "ok: both files edited, previews recorded and mouse reporting toggled"
