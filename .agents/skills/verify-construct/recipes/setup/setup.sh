# A second scripted endpoint on a fixed port: the local server the /setup box
# discovers and adds as a provider. drive.sh's own mock (CONSTRUCT_BASE_URL) is
# the session's endpoint; this one is what /setup adds. Loopback, so the add is
# keyless (#516). The port is fixed because drive.txt is static.
set -e
root=$(git -C "$(dirname "$0")" rev-parse --show-toplevel)
scratch=$(dirname "$WORK")
printf '{"steps":[{"text":"ok"}]}\n' >"$scratch/box-model.json"
"$root/scripts/mock.sh" "$scratch/box" "$scratch/box-model.json" --port 18471 >/dev/null