//! Following one log file across appends, truncation and rotation.
//!
//! The design choice: the open descriptor is kept, so when `logrotate`
//! renames the file away the rest of the old file is still read before the
//! new one is opened; a file shorter than the read position was truncated
//! in place (`copytruncate`) and is read again from the start. Where to
//! start on boot comes from a saved [`Cursor`]: the same file resumes where
//! it was, never re-reading a line it already read, and a gap past
//! `CATCHUP_MAX` (or a first start) begins at the end instead of replaying
//! a large log.

use construct_core::sandbox::Policy;
use construct_core::sandbox::open::open_read;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The most a restart catches up on; past it, the tail starts at the end.
pub(crate) const CATCHUP_MAX: u64 = 4 << 20;
/// The most one poll reads; the rest waits for the next.
const READ_MAX: u64 = 4 << 20;
/// A line longer than this is handed on in pieces.
const PARTIAL_MAX: usize = 64 << 10;

/// Where a tail had read up to: the file (by inode) and the offset after
/// its last complete line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Cursor {
    pub(crate) ino: u64,
    pub(crate) pos: u64,
}

pub(crate) struct Tail {
    path: PathBuf,
    file: Option<File>,
    ino: u64,
    /// Bytes read so far in the open file.
    pos: u64,
    /// The start of a line whose end has not been written yet.
    partial: Vec<u8>,
}

impl Tail {
    /// Start following `path` from `saved`, if it still describes the file
    /// there; the second value says what was skipped, if anything.
    pub(crate) fn open(policy: &Policy, path: &Path, saved: Option<Cursor>) -> (Self, Option<String>) {
        let mut t = Self { path: path.to_path_buf(), file: None, ino: 0, pos: 0, partial: Vec::new() };
        let Ok(f) = open_read(policy, path) else {
            // Not there yet: it is read from its start once it appears.
            return (t, None);
        };
        let Ok(m) = f.metadata() else { return (t, None) };
        let (len, ino) = (m.len(), m.ino());
        let (pos, note) = match saved {
            Some(c) if c.ino == ino && c.pos <= len && len - c.pos <= CATCHUP_MAX => (c.pos, None),
            Some(c) if c.ino == ino && c.pos > len => (0, None),
            Some(c) if c.ino != ino && len <= CATCHUP_MAX => (0, None),
            Some(c) => {
                let gap = if c.ino == ino { len - c.pos } else { len };
                (len, Some(format!("skipped {gap} bytes written while nothing was watching")))
            }
            None => (len, None),
        };
        (t.file, t.ino, t.pos) = (Some(f), ino, pos);
        (t, note)
    }

    /// Where a restart should resume: after the last complete line.
    pub(crate) fn cursor(&self) -> Option<Cursor> {
        self.file.as_ref().map(|_| Cursor { ino: self.ino, pos: self.pos - self.partial.len() as u64 })
    }

    /// The complete lines written since the last poll.
    pub(crate) fn poll(&mut self, policy: &Policy) -> Vec<String> {
        let mut lines = Vec::new();
        let now = std::fs::metadata(&self.path).ok().filter(|_| policy.check_read(&self.path).is_ok());
        match (&self.file, now) {
            (Some(_), Some(m)) if m.ino() == self.ino => {
                if m.len() < self.pos {
                    // Truncated in place: read it again from the start.
                    (self.pos, self.partial) = (0, Vec::new());
                }
                self.read(&mut lines);
            }
            (Some(_), now) => {
                // Rotated away (or removed): finish the old file, then move
                // to the new one, if there is one yet.
                self.read(&mut lines);
                self.flush(&mut lines);
                self.file = None;
                if now.is_some() {
                    self.reopen(policy);
                    self.read(&mut lines);
                }
            }
            (None, Some(_)) => {
                self.reopen(policy);
                self.read(&mut lines);
            }
            (None, None) => {}
        }
        lines
    }

    fn reopen(&mut self, policy: &Policy) {
        let f = open_read(policy, &self.path).ok();
        self.ino = f.as_ref().and_then(|f| f.metadata().ok()).map_or(0, |m| m.ino());
        (self.file, self.pos, self.partial) = (f, 0, Vec::new());
    }

    /// Read from `pos` to the end (at most `READ_MAX`), adding whole lines.
    fn read(&mut self, lines: &mut Vec<String>) {
        let Some(f) = self.file.as_mut() else { return };
        if f.seek(SeekFrom::Start(self.pos)).is_err() {
            return;
        }
        let mut buf = Vec::new();
        let Ok(n) = f.take(READ_MAX).read_to_end(&mut buf) else { return };
        self.pos += n as u64;
        for &b in &buf {
            if b == b'\n' {
                lines.push(line(&std::mem::take(&mut self.partial)));
            } else {
                self.partial.push(b);
                if self.partial.len() >= PARTIAL_MAX {
                    lines.push(line(&std::mem::take(&mut self.partial)));
                }
            }
        }
    }

    /// A rotated file's last line, unterminated, still counts.
    fn flush(&mut self, lines: &mut Vec<String>) {
        if !self.partial.is_empty() {
            lines.push(line(&std::mem::take(&mut self.partial)));
        }
    }
}

fn line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim_end_matches('\r').to_string()
}

/// Saved cursors, one small file per trigger under `$CONSTRUCT_HOME/wakes/`,
/// so two triggers never write the same file.
pub(crate) struct Saved {
    file: PathBuf,
    path: String,
}

#[derive(Serialize, Deserialize)]
struct Row {
    path: String,
    #[serde(flatten)]
    cursor: Cursor,
}

impl Saved {
    pub(crate) fn new(home: &Path, trigger: &str, path: &Path) -> Self {
        let name: String =
            trigger.chars().map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '_' }).collect();
        Self { file: home.join("wakes").join("cursors").join(format!("{name}.json")), path: path.display().to_string() }
    }

    /// The cursor last saved for this trigger and path.
    pub(crate) fn load(&self) -> Option<Cursor> {
        let row: Row = serde_json::from_slice(&std::fs::read(&self.file).ok()?).ok()?;
        (row.path == self.path).then_some(row.cursor)
    }

    pub(crate) fn save(&self, cursor: Cursor) {
        let row = Row { path: self.path.clone(), cursor };
        let Ok(bytes) = serde_json::to_vec(&row) else { return };
        if let Some(dir) = self.file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = construct_core::config::write_atomic(&self.file, &bytes) {
            eprintln!("construct: saving the log cursor {}: {e:#}", self.file.display());
        }
    }
}
