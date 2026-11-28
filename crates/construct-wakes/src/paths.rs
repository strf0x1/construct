//! What a `file` or `log` trigger may look at, and what is there now.
//!
//! The design choice: the paths go through the same `sandbox::Policy` as the
//! agent's read tool, so a wake can never watch what a session could not
//! read; watching `/var/log/...` takes the same `[sandbox] allow_read` line.
//! A trigger names files, directories (walked) or globs; a walk follows no
//! symlink and stops at `MAX_ENTRIES`, so a trigger pointed at a huge tree
//! costs a bounded scan, never an unbounded one.

use construct_core::config::WakeTriggerConfig;
use construct_core::sandbox::{Policy, expand_home};
use construct_core::wake::SourceCtx;
use globset::{Glob, GlobMatcher};
use std::collections::BTreeMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

/// The most files one scan of one trigger looks at.
pub(crate) const MAX_ENTRIES: usize = 10_000;

/// What a scan records of one file: enough to see a change, a rotation or a
/// truncation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub(crate) len: u64,
    pub(crate) mtime_ns: i128,
    pub(crate) ino: u64,
}

impl Stamp {
    pub(crate) fn of(m: &std::fs::Metadata) -> Self {
        Self {
            len: m.len(),
            mtime_ns: i128::from(m.mtime()) * 1_000_000_000 + i128::from(m.mtime_nsec()),
            ino: m.ino(),
        }
    }
}

enum Root {
    /// A file or a directory, as named.
    Exact(PathBuf),
    /// A glob, walked from its literal prefix.
    Glob { base: PathBuf, matcher: GlobMatcher },
}

/// One trigger's watched paths, checked against the session policy.
pub(crate) struct Watched {
    roots: Vec<Root>,
    policy: Policy,
    cwd: PathBuf,
}

impl Watched {
    /// Resolve `cfg`'s paths against `ctx`; an error names the path the
    /// policy refuses and how to allow it.
    pub(crate) fn resolve(cfg: &WakeTriggerConfig, ctx: &SourceCtx) -> anyhow::Result<Self> {
        let policy = Policy::new(&ctx.sandbox, &ctx.cwd, &ctx.paths);
        let mut roots = Vec::new();
        for raw in cfg.watched() {
            let abs = absolute(&ctx.cwd, raw);
            let root = if raw.contains(['*', '?', '[', '{']) {
                let matcher = Glob::new(&abs.to_string_lossy())
                    .map_err(|e| anyhow::anyhow!("wakes[{}]: bad glob {raw:?}: {e}", cfg.name))?
                    .compile_matcher();
                Root::Glob { base: literal_prefix(&abs), matcher }
            } else {
                Root::Exact(abs)
            };
            let checked = match &root {
                Root::Exact(p) => p,
                Root::Glob { base, .. } => base,
            };
            policy.check_read(checked).map_err(|e| {
                anyhow::anyhow!(
                    "wakes[{}]: {e}; a wake reads only what a session may, so add it to [sandbox] allow_read",
                    cfg.name
                )
            })?;
            roots.push(root);
        }
        Ok(Self { roots, policy, cwd: ctx.cwd.clone() })
    }

    pub(crate) fn policy(&self) -> &Policy {
        &self.policy
    }

    /// The single exact path of a `log` trigger.
    pub(crate) fn single(&self) -> Option<&Path> {
        match self.roots.as_slice() {
            [Root::Exact(p)] => Some(p),
            _ => None,
        }
    }

    /// Every regular file the trigger covers now, by path.
    pub(crate) fn scan(&self) -> BTreeMap<PathBuf, Stamp> {
        let mut out = BTreeMap::new();
        for root in &self.roots {
            match root {
                Root::Exact(p) => {
                    // Checked again: a path that did not exist at start may
                    // now be a link to somewhere the policy refuses.
                    if self.policy.check_read(p).is_err() {
                        continue;
                    }
                    match std::fs::metadata(p) {
                        Ok(m) if m.is_file() => {
                            out.insert(p.clone(), Stamp::of(&m));
                        }
                        Ok(m) if m.is_dir() => walk(p, &|_| true, &mut out),
                        _ => {}
                    }
                }
                Root::Glob { base, matcher } => walk(base, &|p| matcher.is_match(p), &mut out),
            }
        }
        out
    }

    /// `p` as a person reads it: relative to the working directory when under it.
    pub(crate) fn show(&self, p: &Path) -> String {
        p.strip_prefix(&self.cwd).unwrap_or(p).display().to_string()
    }
}

fn absolute(cwd: &Path, raw: &str) -> PathBuf {
    let p = expand_home(raw);
    if p.is_absolute() { p } else { cwd.join(p) }
}

/// The directories of `p` before its first component with a glob character.
fn literal_prefix(p: &Path) -> PathBuf {
    let mut base = PathBuf::new();
    for c in p.components() {
        let glob = matches!(c, Component::Normal(s) if s.to_string_lossy().contains(['*', '?', '[', '{']));
        if glob {
            break;
        }
        base.push(c);
    }
    base
}

/// Add every regular file under `dir` that `keep` accepts, following no
/// symlink, until `out` holds `MAX_ENTRIES`.
fn walk(dir: &Path, keep: &dyn Fn(&Path) -> bool, out: &mut BTreeMap<PathBuf, Stamp>) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else { continue };
        for e in entries.flatten() {
            if out.len() >= MAX_ENTRIES {
                return;
            }
            let Ok(m) = e.metadata() else { continue };
            let p = e.path();
            if m.is_dir() {
                stack.push(p);
            } else if m.is_file() && keep(&p) {
                out.insert(p, Stamp::of(&m));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glob_is_walked_from_its_literal_prefix() {
        assert_eq!(literal_prefix(Path::new("/w/src/**/*.rs")), PathBuf::from("/w/src"));
        assert_eq!(literal_prefix(Path::new("/w/logs/app-*.log")), PathBuf::from("/w/logs"));
        assert_eq!(absolute(Path::new("/w"), "a/b.txt"), PathBuf::from("/w/a/b.txt"));
    }
}
