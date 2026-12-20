# A repository with a known branch in the session's working directory.
set -e
git init -q "$WORK"
git -C "$WORK" checkout -q -b feat/workspace-context
git -C "$WORK" config user.email t@t
git -C "$WORK" config user.name t
echo hello > "$WORK/a.txt"
git -C "$WORK" add a.txt
git -C "$WORK" commit -q -m initial
