---
depends: [crates/construct-core/src/config.rs, crates/construct-core/src/config/baked.rs, crates/construct-core/src/project.rs, crates/construct-core/src/prompt.rs, crates/construct-core/src/config_edit/mod.rs]
verified_deps: 7494de6f424235d3
---
# Project versus global

construct keeps global state and per-project state in different places under
`$CONSTRUCT_HOME`:

- **Global settings:** `$CONSTRUCT_HOME/config.toml` applies everywhere.
  The environment overrides it, and a stamped or baked layer sits below it;
  `reference/settings` shows the current value and the layer that set each
  key. Edit the global file for "everywhere" requests.
- **Per-project kit:** `$CONSTRUCT_HOME/projects/<id>/` belongs to the repo or
  directory you are in. It holds the project's learned notes, project skills
  and approved scripts. Use project scope for knowledge or procedures that
  only make sense in this repo; global skills and memory are for methods that
  carry across repos.
- **The repository is not a settings layer.** A `.construct/config.toml` in a
  checkout is never loaded, because a cloned repo must not configure the
  agent that opens it and the workspace is editable outside the settings
  broker. Put settings under `$CONSTRUCT_HOME`, not in the repo.
- **Project settings file:** when the build provides a project settings layer,
  it is `$CONSTRUCT_HOME/projects/<id>/config.toml`, edited through the same
  broker as the global file. It sits between the global file and the
  environment, so it wins over global scalars and adds its allow/deny entries
  to the global lists. Read `reference/settings` to see which file a current
  value came from before editing either one.
