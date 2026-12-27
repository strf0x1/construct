{
  echo "# House rules"
  echo "Run \`make check\` before stopping."
  for i in $(seq 1 400); do echo "filler line $i of the project file"; done
} > "$WORK/AGENTS.md"
