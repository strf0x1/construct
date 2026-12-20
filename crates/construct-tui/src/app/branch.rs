//! The git branch checked out at the session's working directory.
//!
//! The branch is read from `.git/HEAD` (following a worktree's `.git` file),
//! never by spawning git on the draw path, so the first frame stays fast.
//! It is re-read at most once a second when a frame is drawn, and the status
//! line places it between the model and the billing counters.

use super::App;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How often a drawn frame re-reads `.git/HEAD`.
const REFRESH: Duration = Duration::from_secs(1);

/// The branch checked out under `cwd`, `@<short oid>` when detached, or
/// `None` outside a repository. Follows `.git` files for linked worktrees.
pub(super) fn read_branch(cwd: &Path) -> Option<String> {
    let dir = git_dir(cwd)?;
    let head = std::fs::read_to_string(dir.join("HEAD")).ok()?;
    parse_head(head.trim())
}

fn git_dir(cwd: &Path) -> Option<PathBuf> {
    for dir in cwd.ancestors() {
        let g = dir.join(".git");
        if g.is_dir() {
            return Some(g);
        }
        if g.is_file() {
            let text = std::fs::read_to_string(&g).ok()?;
            let line = text.lines().next()?.strip_prefix("gitdir:")?.trim();
            let p = PathBuf::from(line);
            return Some(if p.is_absolute() { p } else { dir.join(p) });
        }
    }
    None
}

fn parse_head(head: &str) -> Option<String> {
    if let Some(reference) = head.strip_prefix("ref:") {
        let r = reference.trim();
        return Some(r.strip_prefix("refs/heads/").unwrap_or(r).to_string());
    }
    let short = head.get(..7).filter(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))?;
    Some(format!("@{short}"))
}

impl App {
    pub(super) fn refresh_branch(&mut self) {
        if self.branch_at.elapsed() < REFRESH {
            return;
        }
        self.branch_at = Instant::now();
        self.branch = read_branch(&self.cwd);
    }

    pub(super) fn branch_name(&self) -> Option<&str> {
        self.branch.as_deref().filter(|b| !b.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_refs_and_detached_oids_read_as_branch_labels() {
        assert_eq!(parse_head("ref: refs/heads/main").as_deref(), Some("main"));
        assert_eq!(parse_head("ref: refs/heads/feat/ergonomics").as_deref(), Some("feat/ergonomics"));
        assert_eq!(parse_head("0123456789abcdef0123456789abcdef01234567").as_deref(), Some("@0123456"));
        assert_eq!(parse_head("not a head"), None);
    }

    #[test]
    fn a_worktree_gitdir_file_leads_to_its_head() {
        let root = std::env::temp_dir().join(format!("construct-branch-{}", std::process::id()));
        let gitdir = root.join("git/worktrees/wt");
        let work = root.join("work");
        std::fs::create_dir_all(&gitdir).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        std::fs::write(gitdir.join("HEAD"), "ref: refs/heads/topic\n").unwrap();
        std::fs::write(work.join(".git"), "gitdir: ../git/worktrees/wt\n").unwrap();
        std::fs::create_dir_all(work.join("sub")).unwrap();
        assert_eq!(read_branch(&work.join("sub")).as_deref(), Some("topic"));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
