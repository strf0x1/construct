//! Changing a running process's wake scripts from outside it (#421): the
//! hub's `construct hub script push|list|remove` reaches `construct peer`,
//! which calls these on the same `WakeScripts` its wake bus filters with.
//!
//! The design choice: a push is validated before it touches the disk, by
//! `wake::load`, the loader the hot reload itself uses, so a script that
//! fails to compile never replaces the file and the previous version stays
//! live (now and after a restart). One that loads is written atomically
//! (a temp file the reloader does not read, then a rename) and reloaded at
//! once under the filter's lock, so it is live before the push is answered
//! and acts on the next event.

use crate::reload::{FILE_MAX, Status};
use crate::wake::{Inner, Origin, WakeScripts, load};
use construct_core::lock::MutexRecover;
use std::io::Write;
use std::sync::MutexGuard;

impl WakeScripts {
    /// Make `source` the wake script `name` if it loads; otherwise leave
    /// everything as it is and say why. `name` must already be a plain
    /// file stem (the hub checks the rule; this refuses anything path-like).
    pub fn push(&self, name: &str, source: &str) -> Result<Status, String> {
        plain(name)?;
        if source.len() as u64 > FILE_MAX {
            return Err(format!("{} bytes, over the {FILE_MAX}-byte limit", source.len()));
        }
        let mut g = self.lock();
        let limits = g.limits;
        if let Err(e) = load(&Origin::operator(name), source, &limits) {
            let tail = if g.library.is_live(name) { "the previous version stays live" } else { "nothing was written" };
            return Err(format!("wakes/{name}.js: {e}; {tail}"));
        }
        let dir = g.library.dir().to_path_buf();
        std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
        // Not `*.js`, so a reload never reads it half-written.
        let tmp = dir.join(format!(".{name}.js.{}.tmp", std::process::id()));
        let written = std::fs::File::create(&tmp)
            .and_then(|mut f| f.write_all(source.as_bytes()).and_then(|()| f.sync_all()))
            .and_then(|()| std::fs::rename(&tmp, dir.join(format!("{name}.js"))));
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("write wakes/{name}.js: {e}"));
        }
        g.reload();
        status_of(&g, name).ok_or_else(|| format!("wakes/{name}.js was written but is not live"))
    }

    /// Delete the wake script `name`; it stops filtering at once.
    pub fn remove(&self, name: &str) -> Result<(), String> {
        plain(name)?;
        let mut g = self.lock();
        let path = g.library.dir().join(format!("{name}.js"));
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(format!("no wake script {name}")),
            Err(e) => return Err(format!("remove wakes/{name}.js: {e}")),
        }
        g.reload();
        Ok(())
    }

    /// Every wake script on disk, live or failed, after a reload.
    pub fn list(&self) -> Vec<Status> {
        let mut g = self.lock();
        g.reload();
        g.library.status()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock_recover()
    }
}

fn status_of(g: &Inner, name: &str) -> Option<Status> {
    g.library.status().into_iter().find(|s| s.name == name)
}

/// A name that cannot leave the scripts directory or hide from the reloader.
fn plain(name: &str) -> Result<(), String> {
    if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\', '\0']) {
        return Err(format!("{name:?} is not a script name"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;

    const GOOD: &str = "export const wake = { on: [\"disk\"] };\nexport function onEvent(e, ctx) { ctx.wake({}); }\n";

    fn scripts(tag: &str) -> (std::path::PathBuf, WakeScripts) {
        let root = std::env::temp_dir().join(format!("cs-push-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let s = WakeScripts::new(root.join("wakes"), root.join("state.sqlite"), Limits::default());
        (root, s)
    }

    #[test]
    fn a_push_that_fails_to_load_leaves_the_live_version_and_the_file() {
        let (root, s) = scripts("keep");
        assert_eq!(s.push("gate", GOOD).unwrap(), Status { name: "gate".into(), live: true, error: None });
        let err = s.push("gate", "export function onEvent( {").unwrap_err();
        assert!(err.contains("wakes/gate.js") && err.contains("the previous version stays live"), "{err}");
        assert_eq!(std::fs::read_to_string(root.join("wakes/gate.js")).unwrap(), GOOD);
        assert_eq!(s.list(), vec![Status { name: "gate".into(), live: true, error: None }]);
        let fresh = s.push("other", "export function onEvent() {}").unwrap_err();
        assert!(fresh.contains("wake = { on") && fresh.contains("nothing was written"), "{fresh}");
        assert!(!root.join("wakes/other.js").exists());
        let names: Vec<_> = std::fs::read_dir(root.join("wakes")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names.len(), 1, "no temp file left behind: {names:?}");

        s.remove("gate").unwrap();
        assert!(s.list().is_empty());
        assert_eq!(s.remove("gate").unwrap_err(), "no wake script gate");
        for bad in ["../x", ".x", "a/b", ""] {
            assert!(s.push(bad, GOOD).is_err(), "{bad:?}");
        }
        let _ = std::fs::remove_dir_all(root);
    }
}
