//! Changing a running process's operator tool scripts from outside it (#548):
//! the hub's `construct hub script push|list|remove --kind tool` reaches
//! `construct peer`, which calls these on the same `ToolScripts` its sessions
//! reload from at a turn's start.
//!
//! The design choice: a push is validated before it touches the disk, by the
//! loader the hot reload itself uses, so a script that fails to compile never
//! replaces the file and the previous version stays live. One that loads is
//! written atomically (a temp file the reloader does not read, then a rename)
//! and the library is refreshed, bumping the generation so each session's
//! catalog picks it up on the next turn.

use super::{Inner, Origin, ToolScripts, load, plain, report};
use crate::reload::{FILE_MAX, Status};
use std::io::Write;

impl ToolScripts {
    /// Make `source` the operator tool script `name` if it loads; otherwise
    /// leave everything as it is and say why. `name` must already be a plain
    /// file stem (the hub checks the rule; this refuses anything path-like).
    pub fn push(&self, name: &str, source: &str) -> Result<Status, String> {
        if !plain(name) {
            return Err(format!("{name:?} is not a script name"));
        }
        if source.len() as u64 > FILE_MAX {
            return Err(format!("{} bytes, over the {FILE_MAX}-byte limit", source.len()));
        }
        let mut g = self.lock();
        let (limits, calls) = (g.limits, g.calls);
        let store = g.store.clone();
        if let Err(e) = load(&Origin::operator(name, &store), source, &limits, calls) {
            let tail = if g.library.is_live(name) { "the previous version stays live" } else { "nothing was written" };
            return Err(format!("tools/{name}.js: {e}; {tail}"));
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
            return Err(format!("write tools/{name}.js: {e}"));
        }
        refresh_operator(&mut g);
        status_of(&g, name).ok_or_else(|| format!("tools/{name}.js was written but is not live"))
    }

    /// Delete the operator tool script `name`; it leaves the next turn's
    /// tool list at once.
    pub fn remove(&self, name: &str) -> Result<(), String> {
        if !plain(name) {
            return Err(format!("{name:?} is not a script name"));
        }
        let mut g = self.lock();
        let path = g.library.dir().join(format!("{name}.js"));
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(format!("no tool script {name}")),
            Err(e) => return Err(format!("remove tools/{name}.js: {e}")),
        }
        refresh_operator(&mut g);
        Ok(())
    }

    /// Every operator tool script on disk, live or failed, after a refresh.
    pub fn list(&self) -> Vec<Status> {
        let mut g = self.lock();
        refresh_operator(&mut g);
        g.library.status()
    }
}

fn refresh_operator(g: &mut Inner) {
    let (limits, calls) = (g.limits, g.calls);
    let store = g.store.clone();
    let changes = g.library.refresh(|name, src| load(&Origin::operator(name, &store), src, &limits, calls));
    let _ = report(&mut g.generation, changes.into_iter(), |name| format!("tools/{name}.js"));
}

fn status_of(g: &Inner, name: &str) -> Option<Status> {
    g.library.status().into_iter().find(|s| s.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Limits;
    use construct_core::config::ScriptConfig;

    const GOOD: &str =
        "export const meta = { description: \"Say hello\" };\nexport function run() { return \"hi\"; }\n";

    fn scripts(tag: &str) -> (std::path::PathBuf, ToolScripts) {
        let root = std::env::temp_dir().join(format!("cs-tool-push-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let s = ToolScripts::new(
            root.join("tools"),
            root.join("state.sqlite"),
            Limits::default(),
            &ScriptConfig::default(),
        );
        (root, s)
    }

    #[test]
    fn a_tool_push_that_fails_keeps_the_live_version_and_writes_nothing() {
        let (root, s) = scripts("keep");
        assert_eq!(s.push("hello", GOOD).unwrap(), Status { name: "hello".into(), live: true, error: None });
        let err = s.push("hello", "export function run( {").unwrap_err();
        assert!(err.contains("tools/hello.js") && err.contains("the previous version stays live"), "{err}");
        assert_eq!(std::fs::read_to_string(root.join("tools/hello.js")).unwrap(), GOOD);
        assert_eq!(s.list(), vec![Status { name: "hello".into(), live: true, error: None }]);
        let fresh = s.push("other", "export function run() {}").unwrap_err();
        assert!(fresh.contains("meta = { description") && fresh.contains("nothing was written"), "{fresh}");
        assert!(!root.join("tools/other.js").exists());
        let names: Vec<_> = std::fs::read_dir(root.join("tools")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names.len(), 1, "no temp file left behind: {names:?}");

        s.remove("hello").unwrap();
        assert!(s.list().is_empty());
        assert_eq!(s.remove("hello").unwrap_err(), "no tool script hello");
        for bad in ["../x", ".x", "a/b", ""] {
            assert!(s.push(bad, GOOD).is_err(), "{bad:?}");
        }
        let _ = std::fs::remove_dir_all(root);
    }
}
