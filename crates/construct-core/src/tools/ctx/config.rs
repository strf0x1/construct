//! The settings files on `Ctx` (#555, ADR 0098; #583): `$CONSTRUCT_HOME/config.toml`
//! and this project's file, reached through `config_edit`'s broker rather
//! than the disk.
//!
//! The design choice: the model's view of each file is remembered when it
//! reads it, so a whole-file `write` is judged against what the model saw,
//! and a change the user made meanwhile is never silently reverted.

use super::Ctx;
use crate::config_edit::{Broker, Report, Target};
use crate::tools::ToolError;
use std::path::Path;

impl Ctx {
    /// The brokered settings file `p` names: the global file or this project's.
    pub(in crate::tools) fn config_target(&self, p: &Path) -> Option<Target> {
        crate::config_edit::target(&self.paths, &self.cwd, p)
    }

    fn broker<'a>(&'a self, target: &Target, redact: &'a (dyn Fn(&str) -> String + Sync)) -> Broker<'a> {
        Broker {
            paths: &self.paths,
            perms: &self.perms,
            cancel: self.cancel.clone(),
            cwd: &self.cwd,
            redact,
            layer: target.layer,
        }
    }

    #[expect(clippy::unwrap_used, reason = "poisoned lock: a panic elsewhere")]
    fn saw_config(&self, path: &Path, disk: Option<String>) {
        let mut seen = self.config_seen.lock().unwrap();
        match disk {
            Some(disk) => {
                seen.insert(path.to_path_buf(), disk);
            }
            None => {
                seen.remove(path);
            }
        }
    }

    #[expect(clippy::unwrap_used, reason = "poisoned lock: a panic elsewhere")]
    fn seen_config(&self, path: &Path) -> Option<String> {
        self.config_seen.lock().unwrap().get(path).cloned()
    }

    /// The file as the model may see it, secrets hidden. `read` remembers
    /// it as seen; a search does not.
    pub(in crate::tools) fn config_view(&self, target: &Target, read: bool) -> Result<String, ToolError> {
        let redact = |s: &str| self.redact(s).text;
        let broker = self.broker(target, &redact);
        let disk = broker.disk()?;
        let view = broker.view(&disk);
        if read {
            self.saw_config(&target.path, Some(disk));
        }
        Ok(view)
    }

    /// Edit the file on disk now: `edit` turns the view into the model's
    /// version of it, and the broker judges, asks and writes.
    pub(in crate::tools) async fn edit_config(
        &self,
        target: &Target,
        edit: impl FnOnce(&str) -> Result<String, ToolError>,
    ) -> Result<Report, ToolError> {
        let redact = |s: &str| self.redact(s).text;
        let broker = self.broker(target, &redact);
        let disk = broker.disk()?;
        let proposed = edit(&broker.view(&disk))?;
        self.settle(&broker, target, &disk, &proposed).await
    }

    /// Replace the file with `content`, judged against the file the model
    /// last read (an existing file must have been read).
    pub(in crate::tools) async fn write_config(&self, target: &Target, content: &str) -> Result<Report, ToolError> {
        let redact = |s: &str| self.redact(s).text;
        let broker = self.broker(target, &redact);
        let disk = broker.disk()?;
        let base = match self.seen_config(&target.path) {
            Some(seen) => seen,
            None if disk.is_empty() => disk,
            None => {
                return Err(ToolError::new(
                    "not_read",
                    "config.toml exists and hasn't been read this session; read it first so nothing is lost",
                ));
            }
        };
        self.settle(&broker, target, &base, content).await
    }

    async fn settle(
        &self,
        broker: &Broker<'_>,
        target: &Target,
        base: &str,
        proposed: &str,
    ) -> Result<Report, ToolError> {
        let report = broker.propose(base, proposed).await.map_err(|e| ToolError::new("config", e))?;
        // What the model wrote is what it has seen now.
        self.saw_config(&target.path, broker.disk().ok());
        Ok(report)
    }
}
