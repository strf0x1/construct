//! Lightweight workspace fingerprinting to detect file modifications made by
//! shell commands (`verify_edits`, #452).
//!
//! Uses `git status --porcelain=v1 -z --untracked-files=all` plus the bytes of
//! modified/untracked files inside a git repo (so build artifacts ignored by
//! `.gitignore` like `target/` never trigger false positives), and falls back
//! to a bounded walk over non-build files outside a git repo.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Bounds for the non-git fallback walk so huge unversioned directories never
/// stall a turn.
const MAX_FILES: usize = 2_000;
const MAX_BYTES: u64 = 16 * 1024 * 1024;
const SKIP_DIRS: &[&str] = &[".git", "target", "node_modules", "__pycache__", ".pytest_cache", ".venv"];

/// A content fingerprint of user-visible workspace files, or `None` if the
/// directory cannot be inspected.
pub(super) fn fingerprint(cwd: &Path) -> Option<u64> {
    if let Some(fp) = git_fingerprint(cwd) {
        return Some(fp);
    }
    walk_fingerprint(cwd)
}

fn git_fingerprint(cwd: &Path) -> Option<u64> {
    let status = Command::new("git")
        .args(["status", "--porcelain=v1", "-z", "--untracked-files=all"])
        .current_dir(cwd)
        .output()
        .ok()?;
    if !status.status.success() {
        return None;
    }
    let mut h = DefaultHasher::new();
    // Include HEAD so commits/resets change the fingerprint even if status matches.
    if let Ok(head) = Command::new("git").args(["rev-parse", "--verify", "HEAD"]).current_dir(cwd).output()
        && head.status.success()
    {
        head.stdout.hash(&mut h);
    }
    status.stdout.hash(&mut h);
    let mut budget = MAX_BYTES;
    let mut iter = status.stdout.split(|&b| b == 0);
    while let Some(entry) = iter.next() {
        if entry.len() < 4 {
            continue;
        }
        let code = &entry[..2];
        let rel = String::from_utf8_lossy(&entry[3..]);
        // Renamed/copied entries emit a second NUL-terminated original path.
        if matches!(code[0], b'R' | b'C') || matches!(code[1], b'R' | b'C') {
            let _ = iter.next();
        }
        hash_file(&cwd.join(rel.as_ref()), rel.as_ref(), &mut h, &mut budget);
    }
    Some(h.finish())
}

fn walk_fingerprint(cwd: &Path) -> Option<u64> {
    let mut files = Vec::new();
    collect_files(cwd, cwd, &mut files)?;
    files.sort();
    let mut h = DefaultHasher::new();
    let mut budget = MAX_BYTES;
    for rel in files {
        hash_file(&cwd.join(&rel), &rel.to_string_lossy(), &mut h, &mut budget);
    }
    Some(h.finish())
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Option<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir).ok()?.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if out.len() >= MAX_FILES {
            return Some(());
        }
        let name = entry.file_name();
        let name_s = name.to_string_lossy();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            if SKIP_DIRS.contains(&name_s.as_ref()) {
                continue;
            }
            collect_files(root, &entry.path(), out)?;
        } else if ft.is_file()
            && let Ok(rel) = entry.path().strip_prefix(root)
        {
            out.push(rel.to_path_buf());
        }
    }
    Some(())
}

fn hash_file(path: &Path, label: &str, h: &mut DefaultHasher, budget: &mut u64) {
    label.hash(h);
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        0u8.hash(h);
        return;
    };
    meta.len().hash(h);
    if !meta.is_file() {
        1u8.hash(h);
        return;
    }
    if meta.len() <= *budget
        && let Ok(bytes) = std::fs::read(path)
    {
        *budget = budget.saturating_sub(meta.len());
        bytes.hash(h);
    } else if let Ok(modified) = meta.modified() {
        modified.hash(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("construct-ws-fp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn non_git_fingerprint_detects_edits_and_ignores_target() {
        let dir = scratch("nongit");
        std::fs::write(dir.join("a.rs"), "fn main() {}\n").unwrap();
        let f1 = fingerprint(&dir).unwrap();
        // Writing into target/ does not move the fingerprint.
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::write(dir.join("target/build.log"), "compiled").unwrap();
        assert_eq!(fingerprint(&dir).unwrap(), f1);
        // Editing a source file does.
        std::fs::write(dir.join("a.rs"), "fn main() { println!(\"hi\"); }\n").unwrap();
        let f2 = fingerprint(&dir).unwrap();
        assert_ne!(f1, f2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn git_fingerprint_detects_repeated_edits_to_dirty_files_and_ignores_gitignored() {
        let dir = scratch("git");
        let git = |args: &[&str]| {
            assert!(
                Command::new("git")
                    .args(args)
                    .current_dir(&dir)
                    .env("GIT_AUTHOR_NAME", "t")
                    .env("GIT_AUTHOR_EMAIL", "t@t")
                    .env("GIT_COMMITTER_NAME", "t")
                    .env("GIT_COMMITTER_EMAIL", "t@t")
                    .status()
                    .unwrap()
                    .success()
            );
        };
        git(&["init", "-q"]);
        std::fs::write(dir.join(".gitignore"), "target/\n").unwrap();
        std::fs::write(dir.join("lib.rs"), "pub fn x() -> i32 { 1 }\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "init"]);

        let f0 = fingerprint(&dir).unwrap();
        // Build output in gitignored target/ leaves the fingerprint unchanged.
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::write(dir.join("target/out"), "artifact").unwrap();
        assert_eq!(fingerprint(&dir).unwrap(), f0);
        // First edit changes it.
        std::fs::write(dir.join("lib.rs"), "pub fn x() -> i32 { 2 }\n").unwrap();
        let f1 = fingerprint(&dir).unwrap();
        assert_ne!(f0, f1);
        // Second edit to the already-dirty file changes it again.
        std::fs::write(dir.join("lib.rs"), "pub fn x() -> i32 { 3 }\n").unwrap();
        let f2 = fingerprint(&dir).unwrap();
        assert_ne!(f1, f2);
        // Brand-new untracked file changes it too.
        std::fs::write(dir.join("extra.rs"), "// new\n").unwrap();
        let f3 = fingerprint(&dir).unwrap();
        assert_ne!(f2, f3);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
