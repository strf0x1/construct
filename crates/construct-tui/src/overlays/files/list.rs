//! The session's file list, rebuilt from the journal's successful `edit` and
//! `write` tool calls. Newest touched first, deduped by resolved path.

use construct_core::agent::Event;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    Edited,
    Created,
    Rewrote,
}

impl Op {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Edited => "edited",
            Self::Created => "created",
            Self::Rewrote => "rewrote",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileEntry {
    pub(crate) path: PathBuf,
    pub(crate) display: String,
    pub(crate) op: Op,
}

struct Pending {
    path: PathBuf,
    display: String,
}

#[derive(Default)]
pub(crate) struct FileList {
    entries: Vec<FileEntry>,
    pending: HashMap<String, Pending>,
}

impl FileList {
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.pending.clear();
    }

    pub(crate) fn entries(&self) -> &[FileEntry] {
        &self.entries
    }

    pub(crate) fn observe(&mut self, ev: &Event, cwd: &Path) {
        match ev {
            Event::ToolStart { id, name, args } if is_writer(name) => {
                if let Some((path, display)) = path_from_args(args, cwd) {
                    self.pending.insert(id.clone(), Pending { path, display });
                }
            }
            Event::ToolEnd { id, name, ok, output, data, .. } if is_writer(name) => {
                let pending = self.pending.remove(id);
                if !ok {
                    return;
                }
                let (path, display) = match pending {
                    Some(p) => (p.path, p.display),
                    None => {
                        let raw = data.as_ref().and_then(|d| d.get("path")).and_then(|v| v.as_str()).or_else(|| {
                            if name == "edit" {
                                output.lines().next().and_then(|l| l.strip_prefix("edited "))
                            } else {
                                None
                            }
                        });
                        match raw.and_then(|r| resolve(r, cwd)) {
                            Some(v) => v,
                            None => return,
                        }
                    }
                };
                let op = if name == "write" {
                    let created = data
                        .as_ref()
                        .and_then(|d| d.get("created"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or_else(|| output.starts_with("created "));
                    if created { Op::Created } else { Op::Rewrote }
                } else {
                    Op::Edited
                };
                self.touch(path, display, op);
            }
            _ => {}
        }
    }

    fn touch(&mut self, path: PathBuf, display: String, op: Op) {
        self.entries.retain(|e| e.path != path);
        self.entries.insert(0, FileEntry { path, display, op });
    }
}

fn is_writer(name: &str) -> bool {
    name == "edit" || name == "write"
}

fn path_from_args(args: &str, cwd: &Path) -> Option<(PathBuf, String)> {
    let v: serde_json::Value = serde_json::from_str(args).ok()?;
    resolve(v.get("path")?.as_str()?, cwd)
}

fn resolve(raw: &str, cwd: &Path) -> Option<(PathBuf, String)> {
    if raw.trim().is_empty() {
        return None;
    }
    let joined = if Path::new(raw).is_absolute() { PathBuf::from(raw) } else { cwd.join(raw) };
    let path = joined.canonicalize().unwrap_or(joined);
    let display = path
        .strip_prefix(cwd)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| path.to_string_lossy().to_string());
    Some((path, display))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn start(id: &str, name: &str, path: &str) -> Event {
        Event::ToolStart { id: id.into(), name: name.into(), args: json!({ "path": path }).to_string() }
    }

    fn end(id: &str, name: &str, ok: bool, data: Option<serde_json::Value>) -> Event {
        Event::ToolEnd {
            id: id.into(),
            name: name.into(),
            ok,
            output: String::new(),
            ms: 1,
            kind: construct_core::tools::OutputKind::Plain,
            data,
            code: None,
            images: vec![],
        }
    }

    #[test]
    fn collects_dedupes_newest_first_and_ignores_failures() {
        let root = std::env::temp_dir().join(format!("construct-files-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.rs"), "a").unwrap();
        std::fs::write(root.join("b.md"), "b").unwrap();
        let cwd = root.canonicalize().unwrap();
        let mut list = FileList::default();
        list.observe(&start("1", "edit", "a.rs"), &cwd);
        list.observe(&end("1", "edit", true, None), &cwd);
        list.observe(&start("2", "write", "b.md"), &cwd);
        list.observe(&end("2", "write", true, Some(json!({ "path": "b.md", "created": true }))), &cwd);
        list.observe(&start("3", "edit", "a.rs"), &cwd);
        list.observe(&end("3", "edit", true, None), &cwd);
        list.observe(&start("4", "edit", "a.rs"), &cwd);
        list.observe(&end("4", "edit", false, None), &cwd);
        list.observe(&start("5", "read", "a.rs"), &cwd);
        list.observe(&end("5", "read", true, None), &cwd);
        let got: Vec<(&str, Op)> = list.entries().iter().map(|e| (e.display.as_str(), e.op)).collect();
        assert_eq!(got, [("a.rs", Op::Edited), ("b.md", Op::Created)]);
        // Absolute paths inside the workspace display relative.
        list.observe(&start("6", "write", &root.join("b.md").to_string_lossy()), &cwd);
        list.observe(&end("6", "write", true, Some(json!({ "path": "b.md", "created": false }))), &cwd);
        assert_eq!(list.entries()[0].display, "b.md");
        assert_eq!(list.entries()[0].op, Op::Rewrote);
        assert_eq!(list.entries().len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }
}
