//! One line of git state for the system prompt: branch, how far it is from
//! its upstream, and how many files are dirty (#497). A model that does not
//! know its tree is behind `origin/main` analyzes, and patches, stale code.
//!
//! The design choice is that this runs `git status` in whatever directory the
//! user opened, which may be a repository nobody trusts, so the call is
//! hardened rather than trusted. `core.fsmonitor` (a command named in the
//! repo's config, run by `status`) is forced off with `-c`, which outranks
//! every config file; `--no-optional-locks` and `GIT_OPTIONAL_LOCKS=0` keep
//! `status` from refreshing and rewriting the index, which would also run a
//! `post-index-change` hook; `core.hooksPath` is pointed at nothing besides;
//! `GIT_DIR`, `GIT_WORK_TREE` and `GIT_INDEX_FILE` are dropped so a stray
//! environment cannot aim git at another repository. The child has no stdin,
//! its own process group (so a timeout kills whatever it started), a hard
//! deadline and a byte cap on what it may print, and the upstream is only the
//! ref last fetched, never a fetch. Anything that goes wrong is no line at
//! all. One vector `-c` cannot name is a clean/smudge filter (`filter.<x>.clean`
//! in the repo's config plus a `.gitattributes` entry), which `status` may run
//! on a file it cannot prove unchanged; the hardening above bounds it (the
//! deadline and the group kill) but cannot remove it.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Hard limit on the whole call; a huge tree or a hung filesystem gives up.
const TIMEOUT: Duration = Duration::from_secs(2);
/// More output than this is read no further (the count is then a floor).
const OUTPUT_CAP: u64 = 4 << 20;
/// Branch and upstream names are shown at most this long.
const NAME_MAX: usize = 60;
/// Where git's own config for this call is overridden, strongest first.
const HARDENED: [&str; 4] = ["-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null"];

/// What `git status --porcelain=v2 --branch` said, reduced to what the line
/// needs.
#[derive(Debug, Default, PartialEq, Eq)]
struct Status {
    /// `None` while detached.
    branch: Option<String>,
    oid: Option<String>,
    upstream: Option<String>,
    /// `(ahead, behind)`; absent with no upstream or one never fetched.
    ahead_behind: Option<(u64, u64)>,
    changed: u64,
    /// Output hit the cap, so `changed` is a floor.
    capped: bool,
}

impl Status {
    fn parse(lines: impl Iterator<Item = String>) -> Self {
        let mut s = Status::default();
        for line in lines {
            if let Some(h) = line.strip_prefix("# branch.") {
                let (key, value) = h.split_once(' ').unwrap_or((h, ""));
                match key {
                    "head" if value != "(detached)" => s.branch = Some(value.to_string()),
                    "oid" => s.oid = Some(value.to_string()),
                    "upstream" => s.upstream = Some(value.to_string()),
                    "ab" => s.ahead_behind = ahead_behind(value),
                    _ => {}
                }
            } else if is_entry(&line) {
                s.changed += 1;
            }
        }
        s
    }

    /// The prompt's line, without the leading `- `.
    fn line(&self) -> String {
        let mut parts = vec![];
        match &self.branch {
            Some(b) => parts.push(crate::text::truncate(b, NAME_MAX)),
            None => match self.oid.as_deref() {
                Some(oid) if oid != "(initial)" => parts.push(format!("detached at {}", crate::text::head(oid, 7))),
                _ => parts.push("detached".to_string()),
            },
        }
        if self.oid.as_deref() == Some("(initial)") {
            parts.push("no commits yet".to_string());
        } else if self.branch.is_some() {
            parts.push(self.upstream_part());
        }
        parts.push(match (self.changed, self.capped) {
            (0, _) => "clean".to_string(),
            (1, false) => "1 file changed".to_string(),
            (n, false) => format!("{n} files changed"),
            (n, true) => format!("{n}+ files changed"),
        });
        format!("git: {}", parts.join(", "))
    }

    fn upstream_part(&self) -> String {
        let Some(up) = &self.upstream else { return "no upstream".to_string() };
        let up = crate::text::truncate(up, NAME_MAX);
        match self.ahead_behind {
            Some((0, 0)) => format!("up to date with {up}"),
            Some((a, 0)) => format!("{a} ahead of {up}"),
            Some((0, b)) => format!("{b} behind {up}"),
            Some((a, b)) => format!("{a} ahead / {b} behind {up}"),
            None => format!("upstream {up} is gone"),
        }
    }
}

/// A changed (`1`, `2`), unmerged (`u`) or untracked (`?`) entry; ignored
/// ones (`!`) are not shown by default.
fn is_entry(line: &str) -> bool {
    line.starts_with(['1', '2', 'u', '?']) && line.as_bytes().get(1) == Some(&b' ')
}

/// `+6 -33` as `(6, 33)`.
fn ahead_behind(value: &str) -> Option<(u64, u64)> {
    let (a, b) = value.split_once(' ')?;
    Some((a.strip_prefix('+')?.parse().ok()?, b.strip_prefix('-')?.parse().ok()?))
}

/// The git state line for `cwd`, computed on a thread started now so it
/// overlaps the rest of session setup; `wait` collects it. `None` when `cwd`
/// is not in a work tree, git is missing, or it failed or timed out.
pub struct Pending(Option<std::thread::JoinHandle<Option<String>>>);

pub fn start(cwd: &Path) -> Pending {
    let cwd: PathBuf = cwd.to_path_buf();
    Pending(std::thread::Builder::new().name("git-state".into()).spawn(move || line(&cwd)).ok())
}

impl Pending {
    pub fn wait(self) -> Option<String> {
        self.0?.join().ok().flatten()
    }
}

/// Run the hardened `git status` and render it; blocks for at most
/// `TIMEOUT` plus a moment.
pub fn line(cwd: &Path) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.args(HARDENED)
        .args(["--no-optional-locks", "status", "--porcelain=v2", "--branch"])
        .current_dir(cwd)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().ok()?;
    let pid = child.id();
    let stop = || {
        // SAFETY: plain syscall on a process group this call created.
        unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
    };
    let Some(out) = child.stdout.take() else {
        stop();
        let _ = child.wait();
        return None;
    };
    let (tx, rx) = mpsc::channel();
    let started = Instant::now();
    let reader = std::thread::spawn(move || {
        let _ = tx.send(read(out));
    });
    let status = rx.recv_timeout(TIMEOUT).ok();
    let done = status.as_ref().is_some_and(|s| !s.capped);
    if !done {
        stop();
    }
    // The group is gone or git is exiting; reap it without ever hanging.
    let exit = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if started.elapsed() < TIMEOUT + Duration::from_millis(500) => {
                std::thread::sleep(Duration::from_millis(2));
            }
            _ => {
                stop();
                let _ = child.wait();
                break None;
            }
        }
    };
    let _ = reader.join();
    let status = status?;
    // A capped read was killed on purpose; otherwise git must have succeeded.
    if !status.capped && !exit?.success() {
        return None;
    }
    Some(status.line())
}

/// Parse git's output as it streams, never holding more than one line.
/// Lines are read as bytes: a path or branch name need not be UTF-8, and
/// one that is not must neither end the count early nor drop the headers.
fn read(out: impl Read) -> Status {
    let mut reader = BufReader::new(out.take(OUTPUT_CAP));
    let mut lines = vec![];
    let mut buf = Vec::new();
    let mut s = Status::default();
    let mut seen = 0u64;
    // Headers come first and are few; entries are only counted.
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => seen += n as u64,
        }
        let text = String::from_utf8_lossy(&buf);
        let line = text.trim_end_matches(['\n', '\r']);
        if line.starts_with("# ") {
            lines.push(line.to_string());
        } else if is_entry(line) {
            s.changed += 1;
        }
    }
    let mut head = Status::parse(lines.into_iter());
    head.changed = s.changed;
    head.capped = seen >= OUTPUT_CAP;
    head
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(out: &str) -> Status {
        Status::parse(out.lines().map(str::to_string))
    }

    const HEADERS: &str = "# branch.oid c0ab4f6d1e2f3a4b5c6d7e8f9a0b1c2d3e4f5a6b
# branch.head bench/menu-size-438-439
# branch.upstream origin/main
# branch.ab +6 -33
";

    #[test]
    fn a_branch_ahead_and_behind_names_both_counts_and_the_dirty_files() {
        let mut out = HEADERS.to_string();
        for i in 0..38 {
            out.push_str(&format!("1 .M N... 100644 100644 100644 aaaa bbbb src/f{i}.rs\n"));
        }
        out.push_str("2 R. N... 100644 100644 100644 aaaa bbbb R100 new.rs\told.rs\n");
        out.push_str("u UU N... 100644 100644 100644 100644 a b c conflict.rs\n");
        out.push_str("? notes.txt\n");
        out.push_str("! target/\n");
        assert_eq!(
            parse(&out).line(),
            "git: bench/menu-size-438-439, 6 ahead / 33 behind origin/main, 41 files changed"
        );
    }

    #[test]
    fn one_sided_and_equal_counts_read_naturally() {
        let with = |ab: &str| format!("# branch.oid abc\n# branch.head main\n# branch.upstream origin/main\n{ab}");
        assert_eq!(parse(&with("# branch.ab +0 -0\n")).line(), "git: main, up to date with origin/main, clean");
        assert_eq!(parse(&with("# branch.ab +2 -0\n")).line(), "git: main, 2 ahead of origin/main, clean");
        assert_eq!(parse(&with("# branch.ab +0 -5\n")).line(), "git: main, 5 behind origin/main, clean");
        // An upstream configured but never fetched has no counts.
        assert_eq!(parse(&with("")).line(), "git: main, upstream origin/main is gone, clean");
    }

    #[test]
    fn no_upstream_says_so() {
        let out = "# branch.oid abc\n# branch.head topic\n1 .M N... 100644 100644 100644 a b x.rs\n";
        assert_eq!(parse(out).line(), "git: topic, no upstream, 1 file changed");
    }

    #[test]
    fn a_detached_head_shows_the_short_sha_and_no_upstream_part() {
        let out = "# branch.oid 0123456789abcdef0123456789abcdef01234567\n# branch.head (detached)\n? a\n? b\n";
        assert_eq!(parse(out).line(), "git: detached at 0123456, 2 files changed");
    }

    #[test]
    fn a_new_repository_has_no_commits_yet() {
        let out = "# branch.oid (initial)\n# branch.head main\n";
        assert_eq!(parse(out).line(), "git: main, no commits yet, clean");
    }

    #[test]
    fn a_clean_tree_is_clean_and_a_capped_count_is_a_floor() {
        assert_eq!(parse(HEADERS).line(), "git: bench/menu-size-438-439, 6 ahead / 33 behind origin/main, clean");
        let capped = Status { changed: 90_000, capped: true, branch: Some("m".into()), ..Status::default() };
        assert!(capped.line().ends_with("90000+ files changed"), "{}", capped.line());
    }

    #[test]
    fn long_names_are_cut_so_a_hostile_branch_cannot_fill_the_prompt() {
        let out = format!("# branch.oid abc\n# branch.head {}\n", "x".repeat(500));
        assert!(parse(&out).line().len() < 120);
    }

    #[test]
    fn read_counts_entries_without_keeping_them() {
        let mut out = HEADERS.to_string();
        for i in 0..1000 {
            out.push_str(&format!("? f{i}\n"));
        }
        let s = read(out.as_bytes());
        assert_eq!((s.changed, s.capped), (1000, false));
        assert_eq!(s.ahead_behind, Some((6, 33)));
    }

    #[test]
    fn a_path_that_is_not_utf8_is_still_counted() {
        let mut out = HEADERS.as_bytes().to_vec();
        out.extend_from_slice(b"? caf\xe9.txt\n? after.txt\n");
        let s = read(&out[..]);
        assert_eq!(s.changed, 2);
        assert_eq!(s.branch.as_deref(), Some("bench/menu-size-438-439"));
    }

    fn git(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(dir)
            .stdin(Stdio::null())
            .output()
            .is_ok_and(|o| o.status.success());
        assert!(ok, "git {args:?}");
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("construct-gitstate-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn outside_a_repository_there_is_no_line() {
        let dir = scratch("none");
        assert_eq!(line(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_repository_that_names_an_fsmonitor_command_does_not_get_it_run() {
        let dir = scratch("fsmonitor");
        git(&dir, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        git(&dir, &["add", "a.txt"]);
        git(&dir, &["commit", "-q", "-m", "one"]);
        let marker = std::env::temp_dir().join(format!("construct-gitstate-ran-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        // A hook outside the work tree, so it adds no files of its own.
        let hook = scratch("fsmonitor-hook").join("hook.sh");
        std::fs::write(&hook, format!("#!/bin/sh\ntouch {}\n", marker.display())).unwrap();
        std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        git(&dir, &["config", "core.fsmonitor", hook.to_str().unwrap()]);
        std::fs::write(dir.join("a.txt"), "changed").unwrap();
        // Control: plain `status` runs the repo's command.
        git(&dir, &["status", "--porcelain"]);
        assert!(marker.exists(), "the control run should have fired the fsmonitor command");
        std::fs::remove_file(&marker).unwrap();
        assert_eq!(line(&dir).as_deref(), Some("git: main, no upstream, 1 file changed"));
        assert!(!marker.exists(), "the repo's fsmonitor command ran");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
