//! Where construct finds itself to start the sandbox helper, and what it says
//! when that fails.
//!
//! One design choice: on Linux the helper is spawned from `/proc/self/exe`,
//! never from the path `current_exe()` reads out of it. An upgrade renames a
//! new file over the installed binary, and from then on that path ends in
//! `(deleted)` and spawning it fails with ENOENT, although this process still
//! runs fine from the old inode, which `/proc/self/exe` keeps pointing at (and
//! so parent and helper are always the same build). Elsewhere there is no such
//! link, so the path is used and a failed spawn is explained (`spawn_error`).

use std::path::PathBuf;

/// The executable that starts a child as this same construct.
pub fn self_exe() -> PathBuf {
    #[cfg(target_os = "linux")]
    {
        PathBuf::from("/proc/self/exe")
    }
    #[cfg(not(target_os = "linux"))]
    {
        std::env::current_exe().unwrap_or_else(|_| PathBuf::from("construct"))
    }
}

/// What a failed spawn of a sandboxed child means when construct's own binary
/// is gone: a "not found" while `self_exe()` does not exist. `None` for any
/// other error, which is about something else and is reported as it came.
pub fn binary_gone(e: &std::io::Error) -> Option<String> {
    let exe = self_exe();
    (e.kind() == std::io::ErrorKind::NotFound && !exe.exists()).then(|| {
        format!(
            "construct's binary ({}) was replaced or removed since this session started; restart construct",
            exe.display()
        )
    })
}

/// The tool text for a failed spawn: `spawn failed: <error>`, or the reason
/// from `binary_gone` where that is the cause.
pub fn spawn_error(e: &std::io::Error) -> String {
    format!("spawn failed: {}", binary_gone(e).unwrap_or_else(|| e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_that_is_not_about_the_binary_keeps_its_form() {
        let e = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(spawn_error(&e).starts_with("spawn failed: "));
        assert!(!spawn_error(&e).contains("replaced"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_spawns_from_the_kernels_link() {
        assert_eq!(self_exe(), PathBuf::from("/proc/self/exe"));
    }
}
