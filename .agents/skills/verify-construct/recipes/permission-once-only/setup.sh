# A fake Homebrew prefix whose bin is on PATH (drive.env), readable but not
# writable: `brew install` fails as brew does, ownership advice and all.
prefix="$OUTSIDE/homebrew"
mkdir -p "$prefix/bin" "$prefix/Cellar"
cat >"$prefix/bin/brew" <<'SH'
#!/bin/sh
prefix=$(cd "$(dirname "$0")/.." && pwd -P)
if mkdir -p "$prefix/Cellar/$2" 2>/dev/null && touch "$prefix/Cellar/$2/INSTALL_RECEIPT" 2>/dev/null; then
  echo "==> Pouring $2"; exit 0
fi
echo 'Error: The following directories are not writable by your user:'
echo "$prefix/Cellar"
echo
echo 'You should change the ownership of these directories to your user.'
echo "  sudo chown -R $(whoami) $prefix/Cellar"
exit 1
SH
chmod 755 "$prefix/bin/brew"
real=$(cd "$prefix" && pwd -P)
printf '[sandbox]\nallow_read = ["%s"]\n' "$real" >"$CHOME/config.toml"
