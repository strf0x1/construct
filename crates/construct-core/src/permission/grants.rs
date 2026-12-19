//! What has been approved for the session, and what no prompt may offer.
//!
//! Protected places (`~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.kube`, credential
//! files, the bench key files, and construct's own home, whose config,
//! journals and memory are reached through construct's tools, #64, #450) are
//! never auto-allowed or opened by a permission rule. Except for `~/.ssh`, a
//! prompt never offers one, never approves one for the session, and never
//! includes one in a folder grant: the only way in is a path typed into
//! `config.toml`, which `Policy::new` still honours. `~/.ssh` is the one
//! credential folder the user may approve as a whole, so `ssh` can use their
//! config and keys (ADR 0100). An agent that has read the bench keys once is
//! the reason the rest of this list exists (docs/adr/0004).
//!
//! A write where the user's shell finds its commands (`runs_outside`) can be
//! approved, but only for one call (#554).

use super::Access;
use crate::sandbox::Policy;
use crate::sandbox::secret_files::{in_ssh_dir, ssh_dir};
use std::path::{Path, PathBuf};

/// Under `$HOME`; all but `.ssh` are closed to prompts.
const PROTECTED: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".kube",
    ".docker/config.json",
    ".config/gh",
    ".netrc",
    ".npmrc",
    ".pypirc",
    ".git-credentials",
    ".config/construct-bench.key",
    ".config/construct-bench-jev.key",
];

fn protected_roots() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = match std::env::var_os("HOME").map(PathBuf::from) {
        Some(home) => PROTECTED.iter().map(|r| Policy::real(&home.join(r))).collect(),
        None => vec![],
    };
    out.extend(crate::home::Paths::resolve().ok().map(|p| Policy::real(&p.home)));
    out
}

/// Whether `p` is inside construct's own home (config, journals, memory,
/// skills), which its tools reach and a prompt never offers.
pub fn in_construct_home(p: &Path) -> bool {
    crate::home::Paths::resolve().is_ok_and(|c| Policy::real(p).starts_with(Policy::real(&c.home)))
}

/// Whether `p` sits under a credential root (or construct's own home).
pub fn protected(p: &Path) -> bool {
    let real = Policy::real(p);
    protected_roots().iter().any(|root| real.starts_with(root))
}

/// Whether `p` is a protected place no prompt may offer: everything in
/// [`protected`] except `~/.ssh`, which the user can approve explicitly.
pub fn never_offered(p: &Path) -> bool {
    protected(p) && !in_ssh_dir(p)
}

/// Whether granting `p` reaches a protected place or construct's home: `p`
/// is one, is inside one, or holds one (`/`, `~`). A config edit never
/// writes such a grant (#555).
pub fn reaches_protected(p: &Path) -> bool {
    let real = Policy::real(p);
    protected_roots().iter().any(|root| real.starts_with(root) || root.starts_with(&real))
}

/// The folder holding `path`, if approving that folder instead of the one
/// path is reasonable (`grantable`). A path that is itself a folder has none.
pub fn folder_for(path: &Path) -> Option<PathBuf> {
    if path.is_dir() {
        return None;
    }
    let parent = path.parent()?;
    grantable(parent).then(|| parent.to_path_buf())
}

/// Whether approving all of `dir` is reasonable: it is two levels below `/`
/// or deeper, isn't `$HOME` or above it, and holds nothing protected.
pub fn grantable(dir: &Path) -> bool {
    let home = std::env::var_os("HOME").map(|h| Policy::real(Path::new(&h)));
    let ssh = ssh_dir();
    let unofferable =
        protected_roots().into_iter().any(|r| ssh.as_ref().is_none_or(|s| !r.starts_with(s)) && r.starts_with(dir));
    dir.components().count() >= 3 && !home.is_some_and(|h| h.starts_with(dir)) && !unofferable
}

/// Whether writing at `p` changes what the user's own shell runs, outside the
/// sandbox, the next time it runs it: `p` is inside, or holds, a directory on
/// `PATH` that `base` can't already write. A grant there must last one call
/// (#554): writing `/opt/homebrew/bin` once installs a program, writing it
/// for the session is a way out of the sandbox.
pub fn runs_outside(p: &Path, base: &Policy) -> bool {
    let Some(path) = std::env::var_os("PATH") else { return false };
    let home = std::env::var_os("HOME").map(|h| Policy::real(Path::new(&h)));
    on_path(p, base, &path, home.as_deref())
}

/// `runs_outside` for a given `PATH` value and `$HOME`.
fn on_path(p: &Path, base: &Policy, path: &std::ffi::OsStr, home: Option<&Path>) -> bool {
    let real = Policy::real(p);
    runnable(path, home, |dir| base.check_write(dir).is_ok())
        .iter()
        .any(|root| real.starts_with(root) || root.starts_with(&real))
}

/// The directories on `path` (a `PATH` value) that `writable` says no to,
/// each widened to the prefix holding it when it is a `bin` or `sbin`: what
/// `/opt/homebrew/bin` and `~/.local/bin` link to lives beside them (brew's
/// `Cellar`, uv's `share/uv/tools`). A prefix one level below `/` (`/usr`),
/// or at or above `home`, is too wide, so the directory stays as it is.
fn runnable(path: &std::ffi::OsStr, home: Option<&Path>, writable: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = vec![];
    for dir in std::env::split_paths(path).filter(|d| d.is_absolute()) {
        let dir = Policy::real(&dir);
        // `/` on `PATH` would make every write once-only; it is no prefix.
        if dir.parent().is_none() || writable(&dir) {
            continue;
        }
        let root = match (dir.file_name().and_then(|n| n.to_str()), dir.parent()) {
            (Some("bin" | "sbin"), Some(prefix))
                if prefix.components().count() >= 3 && !home.is_some_and(|h| h.starts_with(prefix)) =>
            {
                prefix.to_path_buf()
            }
            _ => dir,
        };
        if !out.contains(&root) {
            out.push(root);
        }
    }
    out
}

/// Paths the session has approved, as roots the sandbox policy takes.
#[derive(Debug, Clone, Default)]
pub struct Roots {
    pub read: Vec<PathBuf>,
    pub write: Vec<PathBuf>,
}

impl Roots {
    pub fn add(&mut self, access: Access, p: PathBuf) {
        let list = match access {
            Access::Read => &mut self.read,
            Access::Write => &mut self.write,
        };
        if !list.contains(&p) {
            list.push(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_ssh_are_protected_and_never_inside_an_offered_folder() {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        for rel in [
            ".ssh/id_ed25519",
            ".gnupg",
            ".aws/config",
            ".aws/credentials",
            ".kube/config",
            ".docker/config.json",
            ".config/gh/hosts.yml",
            ".netrc",
            ".npmrc",
            ".pypirc",
            ".git-credentials",
            ".config/construct-bench.key",
            ".config/construct-bench-jev.key",
        ] {
            assert!(protected(&home.join(rel)), "expected protected: {rel}");
        }
        assert!(!protected(&home.join("some-sibling-repo/README.md")));
        let construct = crate::home::Paths::resolve().unwrap().home;
        assert!(protected(&construct.join("config.toml")));
        // The folder holding a protected file is not on offer; one that
        // merely sits beside it is.
        assert_eq!(folder_for(&home.join(".config/construct-bench.key")), None);
        assert_eq!(folder_for(&home.join(".config/other.toml")), None);
        assert_eq!(folder_for(&home.join(".docker/other.json")), None);
        assert_eq!(folder_for(&home.join("some-sibling-repo/src/lib.rs")), Some(home.join("some-sibling-repo/src")));
        // `~/.ssh` is the one credential folder a prompt may offer, while it
        // still stays protected from auto-allow and permission rules.
        assert_eq!(folder_for(&home.join(".ssh/id_ed25519")), Some(home.join(".ssh")));
        assert!(!never_offered(&home.join(".ssh/id_ed25519")));
        assert!(never_offered(&home.join(".aws/credentials")));
        assert!(never_offered(&construct.join("config.toml")));
        // Nothing at or above $HOME is offered.
        assert_eq!(folder_for(&home.join("notes.txt")), None);
    }

    #[test]
    fn a_write_on_path_outside_the_sandbox_is_once_only() {
        // Under a root that doesn't exist, so no symlink (macOS's `/home`) moves them.
        let home = Path::new("/nowhere-554/me");
        let path = std::env::join_paths([
            "/nowhere-554/homebrew/bin",
            "/nowhere-554/homebrew/sbin",
            "/nowhere-554/me/.local/bin",
            "/nowhere-554/me/bin",
            "/usr/bin",
            "/nowhere-554/work/node_modules/.bin",
            "relative/bin",
            "/",
        ])
        .unwrap();
        let roots = runnable(&path, Some(home), |d| d.starts_with("/nowhere-554/work"));
        // A bin's prefix, unless that is one level below `/` or `$HOME` itself;
        // what the sandbox already writes (the workspace) and relative or root
        // entries are not on the list.
        let want: Vec<PathBuf> = ["/nowhere-554/homebrew", "/nowhere-554/me/.local", "/nowhere-554/me/bin", "/usr/bin"]
            .iter()
            .map(PathBuf::from)
            .collect();
        assert_eq!(roots, want);

        // Real directories: a prefix's bin on PATH, and the workspace.
        let base = std::env::temp_dir().join(format!("construct-grants-path-{}", std::process::id()));
        std::fs::create_dir_all(base.join("prefix/bin")).unwrap();
        std::fs::create_dir_all(base.join("work")).unwrap();
        let (prefix, work) = (Policy::real(&base.join("prefix")), Policy::real(&base.join("work")));
        let policy = Policy { write: vec![work.clone()], ..Policy::default() };
        let path = std::env::join_paths([prefix.join("bin"), work.clone()]).unwrap();
        let checks = [
            on_path(&prefix.join("bin/tool"), &policy, &path, Some(home)),
            on_path(&prefix.join("Cellar/tool/1.0"), &policy, &path, Some(home)),
            on_path(&base, &policy, &path, Some(home)),
            on_path(&base.join("elsewhere/x"), &policy, &path, Some(home)),
            on_path(&work.join("x"), &policy, &path, Some(home)),
        ];
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(checks, [true, true, true, false, false], "bin, beside bin, above it, elsewhere, the workspace");
    }

    #[test]
    fn a_root_is_kept_once() {
        let mut r = Roots::default();
        r.add(Access::Write, "/b".into());
        r.add(Access::Write, "/b".into());
        assert_eq!(r.write, [PathBuf::from("/b")]);
        assert!(r.read.is_empty());
    }
}
