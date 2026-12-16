set -eu
test "$(grep -c '|tool_end|.*"write"' "$EVIDENCE/journal.txt")" = 2
test -f "$WORK/notes.md"
test -f "$WORK/lib.rs"
grep -q '^# Session notes' "$WORK/notes.md"
grep -q '^pub fn add' "$WORK/lib.rs"
grep -q '^// edited by external editor' "$WORK/lib.rs"
test -f "$OUTSIDE/editor-called"
grep -q 'lib\.rs$' "$OUTSIDE/editor-called"
grep -aFq $'\x1b[?1049l' "$EVIDENCE/raw.log"
grep -aFq $'\x1b[?1049h' "$EVIDENCE/raw.log"
echo "ok: two writes journaled, markdown and rust viewed, external editor edited lib.rs and TUI restored"
