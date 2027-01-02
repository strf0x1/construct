# 0111 — Only what a command opens counts as a sandbox block

Status: accepted. 2027-01-02.

## Context

Since #64 the shell tool reads a command's words before running it, names the
paths outside the sandbox, and after three blocked calls in a turn refuses any
command that names one. That stops a weak model searching the disk.

In six real projects (2027-01-02) it also fired on harmless commands. Two
things were wrong. Every word counted as a path, including code in a heredoc
(`if p == '/':`, `n / 2`) and the pattern in `grep '/tmp' blob`. And a command
that succeeded, with no refusal anywhere, still counted towards the three.
One session had a test server and two searches refused this way; its model
then spelled `/tmp` in hex to get past the check.

## Decision

- A heredoc's body, a comment, `$((…))` and the pattern or script given to
  `grep`, `rg`, `sed` or `awk` are data: they name nothing outside the
  sandbox. A heredoc given to a shell is still read as commands.
- Secret files are looked for in every word, data or not. The sandbox cannot
  refuse `.env` inside the workspace, so this check is all there is.
- A call counts as blocked when it failed, when its output shows a refusal, or
  when it hides its errors (`2>/dev/null`, `2>&1 |`; `hides_errors`). A
  success that would have shown a refusal is not counted. It still gets the
  note about the path, because a program can report "missing" and exit 0.
- A lone `/` between spaces in a command's output is not a path.

## Consequences

Landlock and Seatbelt enforce the boundary exactly as before; this changes
only what is asked about ahead, noted and counted.

A script in a heredoc that opens an outside path and swallows the error is no
longer noted, the same as `python3 -c`. If it lets the error through, the
output check still names the path and asks.

A flag we don't know takes a value (`git grep`, an unlisted `grep` option)
leaves the pattern read as a path, as before.

## Evidence

`code_patterns_and_sums_name_nothing` in `permission/named.rs` holds the
commands from those sessions; `harmless_commands_never_trip_the_stop` and
`hidden_sandbox_denials_still_reach_the_model_and_a_hunt_is_stopped` in
`construct-dev/tests/permission.rs` hold both sides of the stop.
