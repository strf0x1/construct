#!/bin/sh
# Exercise site/install.sh against a local, release-shaped tree.
#
#   scripts/test-install.sh DIR [--target TARGET]
#
# DIR holds vTEST/construct-<target>.tar.gz and its .sha256, exactly as a
# published release does. The script serves DIR on 127.0.0.1, runs the
# installer against it through the CONSTRUCT_RELEASES_URL test hook, and
# checks:
#
#   - the binary installs and runs, and no staging file is left behind
#   - a corrupted archive is refused, leaving an existing install untouched
#
# Nothing is published and GitHub isn't contacted. Needs python3 (for the
# server), tar, and sha256sum or shasum.

set -eu

version=vTEST

say() { printf 'test-install: %s\n' "$*" >&2; }
fail() { say "error: $*"; exit 1; }

usage() {
    cat >&2 <<'EOF'
usage: test-install.sh DIR [--target TARGET]

  DIR             directory holding vTEST/construct-<target>.tar.gz and .sha256
  --target T     test this target; default: the one archive in DIR
EOF
}

sha256() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print $1}'
    else
        fail "need sha256sum or shasum"
    fi
}

tree=""
target=""
while [ $# -gt 0 ]; do
    case "$1" in
        --target) [ $# -ge 2 ] || fail "--target needs a value"; target=$2; shift 2 ;;
        --target=*) target=${1#*=}; shift ;;
        -h | --help) usage; exit 0 ;;
        --*) usage; fail "unknown option: $1" ;;
        *) [ -z "$tree" ] || fail "give one release tree"; tree=$1; shift ;;
    esac
done
[ -n "$tree" ] || { usage; fail "give the directory holding $version/"; }
[ -d "$tree/$version" ] || fail "$tree has no $version/ directory"

release_dir="$tree/$version"

if [ -n "$target" ]; then
    asset="construct-$target.tar.gz"
    [ -f "$release_dir/$asset" ] || fail "$release_dir/$asset is missing"
else
    # Exactly one archive means the tree was shaped for one target; take its
    # name. A tree holding several is ambiguous, so ask.
    count=0
    found=""
    for f in "$release_dir"/construct-*.tar.gz; do
        [ -f "$f" ] || continue
        count=$((count + 1))
        found=$f
    done
    [ "$count" -eq 1 ] || fail "expected one construct-*.tar.gz in $release_dir (found $count); pass --target"
    asset=${found##*/}
    target=${asset%.tar.gz}
    target=${target#construct-}
    [ -n "$target" ] || fail "can't read a target out of $asset"
fi
[ -f "$release_dir/$asset.sha256" ] || fail "$release_dir/$asset.sha256 is missing"

script_dir=$(CDPATH='' cd -P -- "$(dirname -- "$0")" && pwd -P)
install_sh="$script_dir/../site/install.sh"
[ -f "$install_sh" ] || fail "no installer at $install_sh"

command -v python3 >/dev/null 2>&1 || fail "need python3 for the local release server"
command -v tar >/dev/null 2>&1 || fail "need tar"
command -v sha256sum >/dev/null 2>&1 || command -v shasum >/dev/null 2>&1 ||
    fail "need sha256sum or shasum"

work=$(mktemp -d "${TMPDIR:-/tmp}/construct-install-test.XXXXXX")
server_pid=""
cleanup() {
    if [ -n "$server_pid" ]; then
        kill "$server_pid" 2>/dev/null || true
        wait "$server_pid" 2>/dev/null || true
    fi
    rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

# Serve a copy, so the corrupted-archive case never touches the real tree.
mkdir -p "$work/serve" "$work/bin" "$work/keep"
cp -R "$release_dir" "$work/serve/"

port=$(python3 -c 'import socket
s = socket.socket()
s.bind(("127.0.0.1", 0))
print(s.getsockname()[1])
s.close()')
python3 -m http.server "$port" --bind 127.0.0.1 --directory "$work/serve" >"$work/server.log" 2>&1 &
server_pid=$!

base="http://127.0.0.1:$port"
url="$base/$version/$asset"
i=0
while [ "$i" -lt 50 ]; do
    if python3 -c 'import sys, urllib.request
urllib.request.urlopen(sys.argv[1], timeout=1).close()' "$url" 2>/dev/null; then
        break
    fi
    i=$((i + 1))
    sleep 0.1
done
[ "$i" -lt 50 ] || { cat "$work/server.log" >&2; fail "local release server never answered on $url"; }

say "serving $tree/$version on $base"

# The good case: install, then prove the installer picked the expected target
# (the line it logs while downloading) and that the binary runs.
if ! CONSTRUCT_RELEASES_URL=$base sh "$install_sh" --version "$version" --dir "$work/bin" 2>"$work/install.log"; then
    cat "$work/install.log" >&2
    fail "installer failed against a good release"
fi
grep -q "($target)" "$work/install.log" ||
    { cat "$work/install.log" >&2; fail "installer did not select $target"; }
"$work/bin/construct" --version >/dev/null 2>&1 ||
    fail "installed construct doesn't run"
leftovers=$(ls -A "$work/bin")
[ "$leftovers" = construct ] || fail "unexpected files left in $work/bin: $leftovers"
say "installed and ran $target"

# A pre-existing install, and a release whose archive no longer matches its
# published checksum. The installer must stop and leave the old copy alone.
printf '#!/bin/sh\necho original\n' >"$work/keep/construct"
chmod 0755 "$work/keep/construct"
before=$(sha256 "$work/keep/construct")
printf 'corrupted\n' >>"$work/serve/$version/$asset"

if CONSTRUCT_RELEASES_URL=$base sh "$install_sh" --version "$version" --dir "$work/keep" 2>"$work/corrupt.log"; then
    fail "installer accepted a corrupted archive"
fi
grep -qi 'checksum' "$work/corrupt.log" || { cat "$work/corrupt.log" >&2; fail "corrupted archive failed for an unexpected reason"; }
after=$(sha256 "$work/keep/construct")
[ "$before" = "$after" ] || fail "installer replaced an existing binary from a corrupted archive"
[ "$(ls -A "$work/keep")" = construct ] || fail "staging files left in $work/keep"
say "corrupted archive refused; existing install untouched"