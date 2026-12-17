//! What has been approved for the session, and what no prompt may offer.
//!
//! Protected places (`~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.kube`, credential
//! files, the bench key files, and construct's own home, whose config,
//! journals and memory are reached through construct's tools, #64, #450) are
//! never shown in a prompt, never approved by a session grant, and never
//! inside a folder grant: the only way in is a path typed into `config.toml`,
//! which `Policy::new` still honours. An agent that has read the bench keys
//! once is the reason this list exists (docs/adr/0004).

use super::Access;
use crate::sandbox::Policy;
use std::path::{Path, PathBuf};

/// Under `$HOME`; a prompt can't be the way in to any of them.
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

/// Whether `p` is a place a prompt can't approve.
pub fn protected(p: &Path) -> bool {
    let real = Policy::real(p);
    protected_roots().iter().any(|root| real.starts_with(root))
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
    dir.components().count() >= 3
        && !home.is_some_and(|h| h.starts_with(dir))
        && !protected_roots().iter().any(|r| r.starts_with(dir))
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
        // Nothing at or above $HOME is offered.
        assert_eq!(folder_for(&home.join("notes.txt")), None);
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
