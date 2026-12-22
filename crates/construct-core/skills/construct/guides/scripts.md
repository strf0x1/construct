---
depends: [crates/construct-script/src/propose/, crates/construct-script/src/bridge.rs, crates/construct-script/src/lib.rs]
verified_deps: 993a1b8693347ebb
---
# Write and propose a script

A build with scripting lets a project have a JS tool or a wake filter of its
own. Neither runs merely because a file exists: the user approves the exact
source first.

1. Check that this build has the scripting tool by reading `reference/tools`
   with the `skill` tool. If it is absent, tell the user the build has no
   scripts instead of writing files that will not run.
2. Write the proposed file inside the project: a tool at
   `.construct/scripts/tools/<name>.js`, or a wake filter at
   `.construct/scripts/wakes/<name>.js`. The tool's own schema, its
   description, the `ctx` API and the shape of each kind are in the
   `script` tool's definition (visible in `reference/tools`); read it before
   writing the file rather than guessing the exports.
3. Propose it with the scripting tool's `propose` action and the matching
   `kind` (`tool` or `wake`). The proposal dry-runs the script; if it does
   not load, fix the error and propose again. If it loads, the user sees the
   whole source and approves or denies it.
4. On approval, the exact approved bytes are copied into this project's kit
   and run from the next turn (tools) or next event (wakes). Editing the
   `.construct/scripts/...` file afterwards changes nothing until you propose
   it again; it is not the approved copy.
5. Use `list` to see proposed and approved scripts and `remove` to withdraw
   an approval. Removing needs no question. Never copy a script into the
   kit by hand, and never retry a denied proposal without the user asking.
