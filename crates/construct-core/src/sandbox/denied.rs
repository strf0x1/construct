//! What a file tool is told when the policy says no: the path, where to work
//! instead, and how the user can open it up. The text is prose for the model,
//! so it names the scratch dir when the path was a temp one: a model reaching
//! for /tmp wants scratch space, and the sandbox has some.

use super::Policy;
use std::path::Path;

impl Policy {
    pub(super) fn denied(&self, p: &Path, what: &str) -> String {
        // macOS resolves /tmp to /private/tmp before the check, so compare both forms.
        let temp = [Path::new("/tmp").into(), Path::new("/var/tmp").into(), std::env::temp_dir()];
        let under = |t: &std::path::PathBuf| p.starts_with(t) || t.canonicalize().is_ok_and(|c| p.starts_with(c));
        let scratch = if temp.iter().any(under) || is_darwin_user_temp(p) {
            format!(" For scratch files use {}, which is writable ($TMPDIR in shell commands).", self.tmp.display())
        } else {
            String::new()
        };
        format!(
            "blocked by the sandbox: {} is outside the workspace ({what}). Work inside {}.{scratch} If the user wants this path available, they can add it to [sandbox] allow_{what} in construct's config.toml.",
            p.display(),
            self.read.first().map(|p| p.display().to_string()).unwrap_or_default()
        )
    }

    pub(super) fn secret_denied(&self, p: &Path, what: &str) -> String {
        format!(
            "blocked by the sandbox: {} is a secret file ({what}). Secret files are denied to keep credentials out of context; to override, add an explicit path to [sandbox] allow_{what} or a !pattern to [sandbox] deny_read in construct's config.toml.",
            p.display()
        )
    }
}

/// True for macOS's shared per-user temp dir (`/var/folders/<u>/<h>/T/...` or
/// `/private/var/folders/<u>/<h>/T/...`), which Seatbelt keeps closed while
/// redirecting tools to the private `$TMPDIR`.
pub(crate) fn is_darwin_user_temp(p: &Path) -> bool {
    let s = p.to_string_lossy();
    let rest = s.strip_prefix("/private/var/folders/").or_else(|| s.strip_prefix("/var/folders/"));
    let Some(rest) = rest else { return false };
    let mut parts = rest.split('/');
    matches!((parts.next(), parts.next(), parts.next()), (Some(a), Some(b), Some("T")) if !a.is_empty() && !b.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn darwin_user_temp_paths_point_back_to_private_tmpdir() {
        assert!(is_darwin_user_temp(Path::new("/private/var/folders/ab/cdef1234/T/tmp.xyz")));
        assert!(is_darwin_user_temp(Path::new("/var/folders/ab/cdef1234/T")));
        assert!(!is_darwin_user_temp(Path::new("/private/var/folders/ab/cdef1234/C/cache")));
        assert!(!is_darwin_user_temp(Path::new("/var/log/system.log")));
    }
}
