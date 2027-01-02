//! Finding out, after the fact, which paths a shell command was refused.
//!
//! A Landlock or Seatbelt denial is only visible in the command's own output
//! ("cat: /srv/x: Permission denied"), so this reads the paths out of those
//! lines and keeps the ones the policy really doesn't allow. It reads the
//! output whatever the exit code, since `| head` turns a denial into exit 0
//! (#553). It is a heuristic over prose: a miss means the model gets the
//! plain sandbox hint, as before, and a wrong guess costs the user one prompt
//! that names what it will grant.

use super::Access;
use super::grants::{grantable, never_offered};
use crate::sandbox::secret_files::ssh_approval;
use crate::sandbox::{Policy, expand_home};
use std::path::{Path, PathBuf};

/// Words in a refusal line that mean the command was changing something.
const WRITING: &[&str] = &[
    "create", "creat", "touch", "remove", "mkdir", "write", "writing", "rename", "unlink", "move", "install", "chmod",
    "chown",
];

/// A line that says a place can't be written without an EACCES in it: brew's
/// "The following directories are not writable by your user:" (the paths on
/// the lines after it) and pip's "… is not writable by the current user".
/// Matched against the lowercased line.
pub const NOT_WRITABLE: &str = "not writable";

/// More refused paths than this are asked about as the folder holding them
/// all (brew lists about 35 under its prefix), if that folder is grantable.
const COLLAPSE_OVER: usize = 3;

/// The paths in `output`'s permission errors that `policy` doesn't allow, and
/// whether they were wanted for reading or writing. `command` is what
/// produced it, for a bare name the shell said it couldn't find. Protected
/// places are never listed. `None` when nothing is left to ask about.
pub fn blocked_in(policy: &Policy, command: &str, output: &str) -> Option<(Access, Vec<PathBuf>)> {
    let mut found: Vec<(Access, PathBuf)> = vec![];
    let mut keep = |access: Access, real: PathBuf| {
        if never_offered(&real) {
            return;
        }
        let target = ssh_approval(&real).unwrap_or(real);
        if !found.iter().any(|(_, p)| p == &target) {
            found.push((access, target));
        }
    };
    // Inside a "not writable:" list, one path a line until a line that isn't one.
    let mut listing = false;
    for line in output.lines() {
        let lower = line.to_ascii_lowercase();
        let not_writable = lower.contains(NOT_WRITABLE);
        let listed = listing && line.trim_start().starts_with('/');
        listing = (not_writable && line.trim_end().ends_with(':')) || listed;
        let denied = line.contains("Permission denied") || line.contains("Operation not permitted");
        if !(denied || not_writable || listed) {
            continue;
        }
        let said = (not_writable || listed || WRITING.iter().any(|w| lower.contains(w))).then_some(Access::Write);
        for tok in places(line) {
            let real = Policy::real(&expand_home(tok.trim_end_matches('.')));
            match refused(policy, &real, said) {
                Some(Access::Write) => keep(Access::Write, made_in(real)),
                Some(Access::Read) => keep(Access::Read, real),
                None => {}
            }
        }
    }
    for real in unfound(policy, command, output, &std::env::var_os("PATH").unwrap_or_default()) {
        keep(Access::Read, real);
    }
    let access = if found.iter().any(|(a, _)| *a == Access::Write) { Access::Write } else { Access::Read };
    let paths = collapse(found.into_iter().map(|(_, p)| p).collect());
    (!paths.is_empty()).then_some((access, paths))
}

/// The path-like words on `line`, less the program reporting the refusal
/// ("/bin/bash: line 1: /x: Permission denied", or "/bin/bash: line 1: kill:
/// (31861) - Operation not permitted" where no other path appears on the line).
fn places(line: &str) -> Vec<&str> {
    let mut out: Vec<&str> = line
        .split_whitespace()
        // `a / b` and `// note` are code or prose; a refusal writes "/:" or "'/'".
        .filter(|w| !w.trim_matches('/').is_empty())
        .flat_map(|w| w.split([':', '\'', '"', '`', '(', ')', ',', ';', '=']))
        .filter(|t| t.starts_with('/') || t.starts_with("~/"))
        .collect();
    if let Some((program, rest)) = line.split_once(": ")
        && out.first().copied() == Some(program)
        && (out.len() > 1 || rest.contains(": "))
    {
        out.remove(0);
    }
    out
}

/// Where a refused write can be granted: a file not made yet is made in its
/// folder, and neither sandbox can grant a path that isn't there.
fn made_in(real: PathBuf) -> PathBuf {
    match real.parent() {
        Some(dir) if !real.exists() && dir.is_dir() && grantable(dir) => dir.to_path_buf(),
        _ => real,
    }
}

/// What `real` was refused for, when the policy doesn't allow it: writing if
/// the line says so, or if the policy and construct itself can both read it,
/// so reading can't be what failed (brew's lock file under a readable
/// `/opt`). A file only the host can't read is the OS's refusal, not ours.
fn refused(policy: &Policy, real: &Path, said: Option<Access>) -> Option<Access> {
    if said.is_none() && (is_os_bin(real) || is_setuid(real)) {
        return None;
    }
    let readable = policy.check_read(real).is_ok();
    let access = match said {
        Some(access) => access,
        None if readable && host_reads(real) => Access::Write,
        None => Access::Read,
    };
    let allowed = match access {
        Access::Read => readable,
        Access::Write => policy.check_write(real).is_ok(),
    };
    (!allowed).then_some(access)
}

/// Read-only OS binary roots where an unqualified EPERM is an exec or OS
/// denial (e.g. Seatbelt blocking setuid `/bin/ps`), never a write attempt.
fn is_os_bin(real: &Path) -> bool {
    ["/bin", "/sbin", "/usr/bin", "/usr/sbin", "/System"].iter().any(|root| real.starts_with(root))
}

#[cfg(unix)]
fn is_setuid(real: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(real).is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o6000) != 0)
}

#[cfg(not(unix))]
fn is_setuid(_real: &Path) -> bool {
    false
}

/// Whether construct, outside the sandbox, can read `real`. A path that
/// doesn't exist was being created; anything but a file or a folder (a FIFO
/// would block the open) counts as unreadable.
fn host_reads(real: &Path) -> bool {
    match std::fs::metadata(real) {
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        Ok(m) if m.is_dir() => std::fs::read_dir(real).is_ok(),
        Ok(m) if m.is_file() => std::fs::File::open(real).is_ok(),
        Ok(_) => false,
    }
}

/// `bash: foo: command not found` for a `foo` the command runs whose place
/// on `PATH` the policy can't read: typically a symlink (`~/.local/bin/foo`)
/// into an app bundle outside it, which the sandboxed shell can't follow, so
/// it says there is no such command and names no path. The real target, as
/// construct resolves it on `path`, the `PATH` the command inherited.
fn unfound(policy: &Policy, command: &str, output: &str, path: &std::ffi::OsStr) -> Vec<PathBuf> {
    let runs = |name: &str| {
        command.split(|c: char| c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')' | '`')).any(|w| w == name)
    };
    output
        .lines()
        .filter_map(|l| l.trim_end().strip_suffix(": command not found")?.rsplit(": ").next())
        .filter(|name| !name.is_empty() && !name.contains('/') && runs(name))
        .filter_map(|name| std::env::split_paths(path).map(|d| d.join(name)).find(|p| p.symlink_metadata().is_ok()))
        .map(|p| Policy::real(&p))
        .filter(|real| policy.check_read(real).is_err())
        .collect()
}

/// `paths` with any inside another one dropped, and, past `COLLAPSE_OVER`,
/// as the one folder holding them all when that folder may be granted.
fn collapse(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let paths: Vec<PathBuf> =
        paths.iter().filter(|p| !paths.iter().any(|q| q != *p && p.starts_with(q))).cloned().collect();
    if paths.len() <= COLLAPSE_OVER {
        return paths;
    }
    let common = paths.first().and_then(|first| first.ancestors().find(|a| paths.iter().all(|p| p.starts_with(a))));
    match common {
        Some(dir) if grantable(dir) => vec![dir.to_path_buf()],
        _ => paths,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> Policy {
        Policy {
            read: vec!["/work".into()],
            write: vec!["/work".into()],
            system: vec!["/usr".into(), "/opt".into()],
            ..Default::default()
        }
    }

    fn blocked(out: &str) -> Option<(Access, Vec<PathBuf>)> {
        blocked_in(&policy(), "", out)
    }

    #[test]
    fn a_read_refusal_names_the_path_outside_the_policy() {
        let (access, paths) = blocked("cat: /srv/data/x.txt: Permission denied\n[exit 1]").unwrap();
        assert_eq!(access, Access::Read);
        assert_eq!(paths, [PathBuf::from("/srv/data/x.txt")]);
    }

    #[test]
    fn a_write_refusal_asks_for_write() {
        let (access, paths) = blocked("touch: cannot touch '/srv/out/a': Permission denied").unwrap();
        assert_eq!(access, Access::Write);
        assert_eq!(paths, [PathBuf::from("/srv/out/a")]);
        // pip names what it was doing only as "install".
        let pip =
            "ERROR: Could not install packages due to an OSError: [Errno 1] Operation not permitted: '/srv/lib/py'";
        assert_eq!(blocked(pip), Some((Access::Write, vec![PathBuf::from("/srv/lib/py")])));
    }

    #[test]
    fn a_refused_path_the_policy_can_read_was_refused_for_writing() {
        // brew's lock under /opt, which the policy reads: no write word, but
        // reading can't have failed, so it was the write.
        let out = "Error: Operation not permitted @ rb_sysopen - /opt/homebrew-553/var/locks/update.lock";
        assert_eq!(blocked(out), Some((Access::Write, vec![PathBuf::from("/opt/homebrew-553/var/locks/update.lock")])));
    }

    #[test]
    fn not_writable_lists_are_write_asks_collapsed_to_their_folder() {
        let out = "Error: The following directories are not writable by your user:\n\
                   /opt/homebrew-553/share/zsh\n/opt/homebrew-553/share/man\n/opt/homebrew-553/var/log\n\
                   /opt/homebrew-553/Cellar\n\nYou should change the ownership of these directories to your user.\n\
                   sudo chown -R $(whoami) /opt/homebrew-553/share/zsh";
        assert_eq!(blocked(out), Some((Access::Write, vec![PathBuf::from("/opt/homebrew-553")])));
        // A few are listed as they are; a path inside another is dropped.
        let few = "The following directories are not writable:\n/opt/a-553/x\n/opt/a-553/x/y\n/opt/b-553/z\n";
        assert_eq!(blocked(few), Some((Access::Write, vec!["/opt/a-553/x".into(), "/opt/b-553/z".into()])));
        // Paths with nothing under one grantable folder stay a list.
        let spread = "is not writable: /srv/a /var/b /srv/c /etc/d";
        assert_eq!(blocked(spread).unwrap().1.len(), 4);
    }

    #[test]
    fn the_program_reporting_a_refusal_is_not_what_was_refused() {
        let out = "/bin/bash: line 1: /srv/x/y.txt: Operation not permitted";
        assert_eq!(blocked(out), Some((Access::Read, vec![PathBuf::from("/srv/x/y.txt")])));
        // Alone on the line, the path is the refused one.
        assert_eq!(blocked("/srv/z: Permission denied"), Some((Access::Read, vec![PathBuf::from("/srv/z")])));
    }

    #[test]
    fn a_file_a_refused_write_would_have_made_is_asked_about_as_its_folder() {
        let dir = Policy::real(&std::env::temp_dir()).join(format!("construct-paths-made-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("shelf")).unwrap();
        std::fs::write(dir.join("shelf/kept.txt"), "k").unwrap();
        let p = Policy { read: vec![dir.clone()], ..Default::default() };
        let new = format!("/bin/bash: line 1: {}: Operation not permitted", dir.join("shelf/new.txt").display());
        assert_eq!(blocked_in(&p, "", &new), Some((Access::Write, vec![dir.join("shelf")])));
        // A file that is there is asked about itself.
        let kept = format!("bash: {}: Operation not permitted", dir.join("shelf/kept.txt").display());
        assert_eq!(blocked_in(&p, "", &kept), Some((Access::Write, vec![dir.join("shelf/kept.txt")])));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn denials_inside_the_policy_and_in_protected_places_are_not_asked_about() {
        let home = std::env::var("HOME").unwrap();
        let out = format!("cat: /work/f: Permission denied\ncat: {home}/.gnupg/secring.gpg: Permission denied");
        assert_eq!(blocked(&out), None);
        // `~/.ssh` is asked about as its folder once, covering config,
        // known_hosts and identity files together.
        let ssh = Policy::real(&PathBuf::from(&home).join(".ssh"));
        let out = format!("hostkeys_foreach failed for {home}/.ssh/known_hosts: Operation not permitted");
        assert_eq!(blocked(&out), Some((Access::Read, vec![ssh])));
        assert_eq!(blocked("no errors here: /srv/x"), None);
    }

    #[test]
    fn a_readable_path_the_host_cant_read_either_is_not_the_sandbox() {
        let dir = std::env::temp_dir().join(format!("construct-paths-host-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fifo = dir.join("pipe");
        let _ = std::fs::remove_file(&fifo);
        assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());
        let real = Policy::real(&dir);
        let p = Policy { read: vec![real.clone()], ..Default::default() };
        let out = format!("cat: {}: Permission denied", real.join("pipe").display());
        assert_eq!(blocked_in(&p, "", &out), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_command_not_found_through_a_symlink_names_its_target() {
        let dir = Policy::real(&std::env::temp_dir()).join(format!("construct-paths-unfound-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (bin, app) = (dir.join("bin"), dir.join("app"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("tool-553"), "#!/bin/sh\n").unwrap();
        std::os::unix::fs::symlink(app.join("tool-553"), bin.join("tool-553")).unwrap();
        let p = Policy { read: vec![bin.clone()], ..Default::default() };
        let out = "bash: line 1: tool-553: command not found";
        // Only on the PATH the command inherited, and only for a name it runs.
        let path = std::env::join_paths([bin.clone()]).unwrap();
        assert_eq!(unfound(&p, "tool-553 --help | head", out, &path), [app.join("tool-553")]);
        assert_eq!(unfound(&p, "echo hi", out, &path), Vec::<PathBuf>::new());
        assert_eq!(unfound(&p, "tool-553", out, std::ffi::OsStr::new("/nowhere")), Vec::<PathBuf>::new());
        // A target the policy reads is a command that really isn't there.
        let wide = p.widened(std::slice::from_ref(&app), &[]);
        assert_eq!(unfound(&wide, "tool-553", out, &path), Vec::<PathBuf>::new());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn shell_signal_and_os_binary_eperm_are_not_write_denials() {
        let mut p = policy();
        p.system.push("/bin".into());
        assert_eq!(blocked_in(&p, "", "/bin/bash: line 1: kill: (31861) - Operation not permitted"), None);
        assert_eq!(blocked_in(&p, "", "/bin/bash: line 1: /bin/ps: Operation not permitted"), None);
        assert_eq!(
            blocked_in(&p, "", "Could not kickstart service \"construct.hub.abc\": 1: Operation not permitted"),
            None
        );
        // An explicit write verb against a read-only OS path is still detected as a write denial.
        assert_eq!(
            blocked_in(&p, "", "touch: cannot touch '/bin/ps': Permission denied"),
            Some((Access::Write, vec![Policy::real(Path::new("/bin/ps"))]))
        );
    }
}
