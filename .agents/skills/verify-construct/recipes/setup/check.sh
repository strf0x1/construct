# The screen showed the toast; this checks what the harness did: config.toml
# gained [providers.local] pointing at the box, with the scheme and /v1 the
# pasted bare address lacked, keyless (no api_key_secret —
# a loopback server needs none, #516), and the box's model list was cached so
# a model switch can resolve it without another round trip.
set -e
cfg="$CHOME/config.toml"
[ -f "$cfg" ] || { echo "config.toml was not written"; exit 1; }
grep -q '\[providers\.local\]' "$cfg" || { echo "config.toml lacks [providers.local]:"; cat "$cfg"; exit 1; }
grep -q 'base_url = "http://127.0.0.1:18471/v1"' "$cfg" || { echo "provider url wrong:"; cat "$cfg"; exit 1; }
# A fresh config holds only this provider, so no api_key_secret anywhere means
# the loopback add was keyless.
! grep -q 'api_key_secret' "$cfg" || { echo "loopback provider should be keyless:"; cat "$cfg"; exit 1; }
ls "$CHOME"/models/*.json >/dev/null 2>&1 || { echo "model list not cached"; exit 1; }
grep -q 'mock/small' "$CHOME"/models/*.json || { echo "cache lacks the box's models"; exit 1; }
echo "ok: keyless [providers.local] -> box in config.toml; model list cached"