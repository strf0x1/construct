//! A project's approved wake scripts (#436): the kit a `watch` or `peer`
//! registers for its own working directory, loaded beside the operator's
//! scripts between firings.
//!
//! The design choice: a project's wakes load from its kit only —
//! `$CONSTRUCT_HOME/projects/<id>/scripts/wakes/`, where the agent cannot
//! write — and the operator's script of the same name wins, so a project
//! can never shadow what the operator put in `$CONSTRUCT_HOME/scripts/`.

use super::{WakeScripts, load};
use crate::reload::Library;
use crate::sandbox::Limits;
use std::path::{Path, PathBuf};

/// Where a project's approved wake scripts live: in its kit, inside
/// construct's home, where the agent cannot write.
pub(crate) fn approved_dir(kit: &Path) -> PathBuf {
    kit.join("scripts").join("wakes")
}

/// The operator's wake scripts: `$CONSTRUCT_HOME/scripts/wakes/`, which
/// every watch and peer process loads between firings.
pub(crate) fn operator_dir(home: &Path) -> PathBuf {
    home.join("scripts").join("wakes")
}

/// Whether the operator has a wake script called `name` (#436): a
/// proposal's catalog has no watch process's filter to ask, so this looks
/// at the operator's directory itself. The operator's name wins either
/// way, so the proposal refuses to collide with it.
pub(crate) fn operator_has(home: &Path, name: &str) -> bool {
    operator_dir(home).join(format!("{name}.js")).exists()
}

/// Who a script belongs to, which names its errors, its notes and its state.
#[derive(Clone)]
pub(crate) struct Origin {
    /// The script's file name, which is its wake name.
    pub(crate) name: String,
    /// Where it lives, for status lines and note details.
    pub(crate) label: String,
    /// Its state and notes key. The operator's is the bare name, so state
    /// kept before project scripts existed (#417) stays the operator's; a
    /// project's is keyed by its kit, so two projects never meet (#436).
    pub(crate) key: String,
}

impl Origin {
    /// The operator's: `$CONSTRUCT_HOME/scripts/wakes/<name>.js`.
    pub(crate) fn operator(name: &str) -> Self {
        Self { name: name.into(), label: format!("wakes/{name}.js"), key: name.into() }
    }

    /// A project's: `<kit>/scripts/wakes/<name>.js`, keyed by its kit.
    pub(crate) fn project(name: &str, kit: &Path) -> Self {
        let id = kit.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        Self {
            name: name.into(),
            label: format!(".construct/scripts/wakes/{name}.js"),
            key: format!("project/{id}/wakes/{name}"),
        }
    }
}

impl WakeScripts {
    /// This process's project (#436): a `watch` or `peer` whose working
    /// directory is the project loads the kit's approved wake scripts
    /// beside the operator's, between firings. Idempotent.
    pub fn add_project(&self, kit: PathBuf) {
        let mut g = self.locked();
        g.projects.entry(kit.clone()).or_insert_with(|| Library::new(approved_dir(&kit)));
    }
}

/// The check a proposal passes with no filter to ask (#436): the same
/// loader the hot reload uses, under the limits a wake filter runs under,
/// so what a proposal proves is what the project's watch will run.
pub(crate) fn check(name: &str, source: &str, kit: &Path, limits: &Limits) -> Result<(), String> {
    load(&Origin::project(name, kit), source, limits).map(|_| ())
}
