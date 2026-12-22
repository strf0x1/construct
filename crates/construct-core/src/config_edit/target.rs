//! Which settings file a path names: the global `$CONSTRUCT_HOME/config.toml`
//! or this project's file beside its journal and skill kit (#583). The
//! repository's own `.construct/config.toml` is never one of them.

use crate::config::Paths;
use crate::sandbox::Policy;
use std::path::{Path, PathBuf};

/// Which settings file a brokered edit targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    Global,
    Project,
}

/// The settings file a path names: the global file or this project's file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub layer: Layer,
    pub path: PathBuf,
}

/// The brokered settings file `p` names, if any: the global
/// `$CONSTRUCT_HOME/config.toml` or `cwd`'s project file, never a repo file.
pub fn target(paths: &Paths, cwd: &Path, p: &Path) -> Option<Target> {
    let real = Policy::real(p);
    if real == Policy::real(&paths.config()) {
        return Some(Target { layer: Layer::Global, path: paths.config() });
    }
    let project = crate::config::project_config(paths, cwd);
    if real == Policy::real(&project) {
        return Some(Target { layer: Layer::Project, path: project });
    }
    None
}

/// Whether `p` is one of the settings files construct brokers.
pub fn is_config(paths: &Paths, cwd: &Path, p: &Path) -> bool {
    target(paths, cwd, p).is_some()
}
