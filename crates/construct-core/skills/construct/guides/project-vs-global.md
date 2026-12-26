---
depends: [crates/construct-core/src/config.rs, crates/construct-core/src/config/baked.rs, crates/construct-core/src/project.rs, crates/construct-core/src/prompt.rs, crates/construct-core/src/config_edit/mod.rs]
verified_deps: 5c89fd82db6936a2
---
# Project versus global

construct keeps global state and per-project state in different places under
`$CONSTRUCT_HOME`:

- **Global settings:** `$CONSTRUCT_HOME/config.toml` applies everywhere.
  The environment overrides it, and a stamped or baked layer sits below it;
  `reference/settings` shows the current value and the layer that set each
  key. Edit the global file for "everywhere" requests.
- **Project settings:** `$CONSTRUCT_HOME/projects/<id>/config.toml` applies
  only to that repo or directory (the same project id as its journal and
  skill kit). It sits between the global file and the environment: a scalar
  there wins over the global value, and its allow and deny lists add to the
  global lists, so it cannot erase a global refusal or grant. Edit the
  project file for "here" requests; both files use the same broker and
  classes.
- **Per-project kit:** `$CONSTRUCT_HOME/projects/<id>/` also holds the
  project's learned notes, project skills and approved scripts. Use project
  scope for knowledge or procedures that only make sense in this repo;
  global skills and memory are for methods that carry across repos.
- **The repository is not a settings layer.** A `.construct/config.toml` in a
  checkout is never loaded, because a cloned repo must not configure the
  agent that opens it and the workspace is editable outside the settings
  broker. Put settings under `$CONSTRUCT_HOME`, not in the repo.
- Read `reference/settings` to see which file a current value came from
  before editing either one.
