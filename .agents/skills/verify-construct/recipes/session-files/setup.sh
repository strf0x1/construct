cat > "$OUTSIDE/fake-editor.sh" <<'SH'
#!/bin/sh
here=$(dirname "$0")
printf '%s\n' "$1" > "$here/editor-called"
if [ -n "$1" ] && [ -f "$1" ]; then
  printf '\n// edited by external editor\n' >> "$1"
fi
SH
chmod +x "$OUTSIDE/fake-editor.sh"
