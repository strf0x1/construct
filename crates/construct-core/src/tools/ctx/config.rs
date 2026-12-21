//! `config.toml` on `Ctx` (#555, ADR 0098): the one file in construct's home
//! the file tools reach, through `config_edit`'s broker rather than the disk.
//!
//! The design choice: the model's view of the file is remembered when it
//! reads it, so a whole-file `write` is judged against what the model saw,
//! and a change the user made meanwhile is never silently reverted.

use super::Ctx;
use crate::config_edit::{Broker, Report};
use crate::tools::ToolError;
use std::path::Path;

impl Ctx {
    /// Whether `p` is construct's own `config.toml`.
    pub(in crate::tools) fn is_config(&self, p: &Path) -> bool {
        crate::config_edit::is_config(&self.paths, p)
    }

    fn broker<'a>(&'a self, redact: &'a (dyn Fn(&str) -> String + Sync)) -> Broker<'a> {
        Broker { paths: &self.paths, perms: &self.perms, cancel: self.cancel.clone(), cwd: &self.cwd, redact }
    }

    #[expect(clippy::unwrap_used, reason = "poisoned lock: a panic elsewhere")]
    fn saw_config(&self, disk: Option<String>) {
        *self.config_seen.lock().unwrap() = disk;
    }

    #[expect(clippy::unwrap_used, reason = "poisoned lock: a panic elsewhere")]
    fn seen_config(&self) -> Option<String> {
        self.config_seen.lock().unwrap().clone()
    }

    /// The file as the model may see it, secrets hidden. `read` remembers
    /// it as seen; a search does not.
    pub(in crate::tools) fn config_view(&self, read: bool) -> Result<String, ToolError> {
        let redact = |s: &str| self.redact(s).text;
        let broker = self.broker(&redact);
        let disk = broker.disk()?;
        let view = broker.view(&disk);
        if read {
            self.saw_config(Some(disk));
        }
        Ok(view)
    }

    /// Edit the file on disk now: `edit` turns the view into the model's
    /// version of it, and the broker judges, asks and writes.
    pub(in crate::tools) async fn edit_config(
        &self,
        edit: impl FnOnce(&str) -> Result<String, ToolError>,
    ) -> Result<Report, ToolError> {
        let redact = |s: &str| self.redact(s).text;
        let broker = self.broker(&redact);
        let disk = broker.disk()?;
        let proposed = edit(&broker.view(&disk))?;
        self.settle(&broker, &disk, &proposed).await
    }

    /// Replace the file with `content`, judged against the file the model
    /// last read (an existing file must have been read).
    pub(in crate::tools) async fn write_config(&self, content: &str) -> Result<Report, ToolError> {
        let redact = |s: &str| self.redact(s).text;
        let broker = self.broker(&redact);
        let disk = broker.disk()?;
        let base = match self.seen_config() {
            Some(seen) => seen,
            None if disk.is_empty() => disk,
            None => {
                return Err(ToolError::new(
                    "not_read",
                    "config.toml exists and hasn't been read this session; read it first so nothing is lost",
                ));
            }
        };
        self.settle(&broker, &base, content).await
    }

    async fn settle(&self, broker: &Broker<'_>, base: &str, proposed: &str) -> Result<Report, ToolError> {
        let report = broker.propose(base, proposed).await.map_err(|e| ToolError::new("config", e))?;
        // What the model wrote is what it has seen now.
        self.saw_config(broker.disk().ok());
        Ok(report)
    }
}
