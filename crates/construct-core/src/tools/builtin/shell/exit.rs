//! What a failed shell command's output means when the sandbox caused it.
//! The note is appended after the exit code, so the model reads it right at
//! the failure. A linked Git worktree whose metadata is out of reach gets the
//! note a tool source supplies (the `developer` operations, ADR 0030) instead,
//! because widening the sandbox to the source repository is the wrong fix.
//! Core only finds the worktree; it never names the tools that work there.
//! A program that says a place is "not writable" (brew, pip) blames file
//! ownership and suggests changing it; the note says the sandbox did it (#554).

use crate::permission::NOT_WRITABLE;
use crate::sandbox::Policy;
use crate::tools::ctx::Hint;
use crate::tools::{Deck, ToolSources};
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// Landlock denials look like ordinary permission errors; say why.
const DENIED: &str = "\n[sandbox: commands can only reach the workspace, system paths and toolchains; for scratch files use $TMPDIR, not /tmp]";

/// brew's "not writable by your user" and its advice to take ownership: the
/// sandbox refused the write, so new owners or modes would change nothing
/// but the user's system. Names no command, so a weak model has none to relay.
const NOT_OWNERSHIP: &str = "\n[sandbox: the sandbox blocked this write, not file ownership or permissions: do not suggest changing owners or modes. Ask the user to run the command in their own shell, or to approve the write when they are asked.]";

/// Service manager mutations (`launchctl` on macOS, `systemctl` on Linux) fail
/// inside the sandbox with EPERM or launchd EIO; a filesystem hint sends the
/// model on a fruitless hunt for config paths instead of telling the user.
const SERVICE_DENIED: &str = "\n[sandbox: the sandbox blocks managing system or user services (launchctl/systemctl). Do not retry or work around it; give the user the command to run in their own shell.]";

/// Cross-sandbox process signals (`kill`, `pkill`, `killall`) are blocked by
/// Seatbelt (`signal (target same-sandbox)`) and Landlock.
const SIGNAL_DENIED: &str = "\n[sandbox: the sandbox blocks signaling processes started outside this command. Do not retry; ask the user to stop or restart that process in their own shell.]";

/// `/bin/ps` is setuid root on macOS, so Seatbelt refuses `execve("/bin/ps")`
/// even with a permissive profile; `pgrep -lf` is non-setuid and works.
const PS_DENIED: &str = "\n[sandbox: /bin/ps is setuid on macOS and cannot run inside Seatbelt. Use pgrep -lf to inspect running processes instead.]";

/// `[sandbox] network = "off"` shows only as a DNS or connect error, which
/// reads like a flaky network worth trying again.
const NETWORK_DENIED: &str = "\n[sandbox: the network is blocked for shell commands ([sandbox] network = \"off\"). Do not retry; work from what is on disk, or ask the user to run the command in their own shell.]";

/// Names the variables `command` expanded that construct kept from it: an
/// empty one looks unset. `given` is what this call was handed all the same.
/// Not a `[sandbox: …]` note, because nothing was blocked.
pub(super) fn withheld_note(command: &str, allow: &[String], given: &[(String, String)]) -> String {
    let mut names = crate::sandbox::withheld(command, allow);
    names.retain(|n| !given.iter().any(|(k, _)| k == n));
    if names.is_empty() {
        return String::new();
    }
    let fix = if names.iter().any(|n| crate::config::never_passed(n)) {
        ""
    } else {
        " If the command can't work without it, the user can allow the name in [sandbox] allow_env."
    };
    format!(
        "\n[environment: {} set for the user but withheld from tools, because the name or value looks like a credential; here it was empty, not unset by the user.{fix}]",
        match names.as_slice() {
            [one] => format!("${one} is"),
            many => format!("{} are", many.iter().map(|n| format!("${n}")).collect::<Vec<_>>().join(", ")),
        }
    )
}

/// The note for a command run in `cwd` that exited non-zero with `out`, or
/// an empty string when the sandbox has nothing to do with it.
pub(super) fn hint(policy: &Policy, cwd: &Path, sources: &ToolSources, deck: &Deck, out: &str) -> String {
    if policy.off {
        return String::new();
    }
    if git_failed(out)
        && let Some(git_dir) = linked_git_dir(cwd)
        && policy.check_read(&git_dir).is_err()
        && let Some(note) = sources.worktree_note(&git_dir, deck)
    {
        return note;
    }
    if out.to_ascii_lowercase().contains(NOT_WRITABLE) {
        return NOT_OWNERSHIP.into();
    }
    if let Some(note) = non_fs_hint(policy, out) {
        return note.into();
    }
    if out.contains("Permission denied") || out.contains("Operation not permitted") {
        return DENIED.into();
    }
    String::new()
}

/// Non-filesystem sandbox denials (service managers, process signals, macOS
/// setuid `/bin/ps`) matched strictly by stderr line shape so they also work
/// when masked behind a compound command's exit 0 without false-matching code.
pub(super) fn non_fs_hint(policy: &Policy, out: &str) -> Option<&'static str> {
    if policy.off {
        return None;
    }
    if policy.no_network && network_failed(out) {
        return Some(NETWORK_DENIED);
    }
    if service_denied(out) {
        return Some(SERVICE_DENIED);
    }
    if signal_denied(out) {
        return Some(SIGNAL_DENIED);
    }
    if ps_denied(out) {
        return Some(PS_DENIED);
    }
    None
}

/// What the hint in a failed command's `out` was about. `/bin/ps` has an
/// in-sandbox replacement (`pgrep -lf`) and a blocked network is a setting,
/// so neither trips the file-search circuit breaker (`SHELL_STOP_AFTER`).
pub(super) fn kind(out: &str) -> Hint {
    let has = |note: &str| out.contains(note.trim_start());
    if !out.contains("[sandbox:") || has(PS_DENIED) || has(NETWORK_DENIED) {
        Hint::None
    } else if has(SERVICE_DENIED) || has(SIGNAL_DENIED) {
        Hint::Other
    } else {
        Hint::Path
    }
}

/// A fetch that failed for want of a network, by the shape of the lines curl,
/// git, ssh, pip, npm and cargo print.
fn network_failed(out: &str) -> bool {
    const STARTS: &[&str] = &["curl: (6)", "curl: (7)", "ssh: Could not resolve hostname", "ssh: connect to host"];
    const SAYS: &[&str] = &[
        "Could not resolve host: ",
        "Temporary failure in name resolution",
        "nodename nor servname provided",
        "failed to lookup address information",
        "getaddrinfo ENOTFOUND",
        "Network is unreachable",
    ];
    out.lines().map(str::trim).any(|l| STARTS.iter().any(|s| l.starts_with(s)) || SAYS.iter().any(|s| l.contains(s)))
}

fn service_denied(out: &str) -> bool {
    out.lines().any(|line| {
        let l = line.trim();
        (l.starts_with("Could not kickstart service ") && l.contains("Operation not permitted"))
            || (l.starts_with("Boot-out failed:") && l.contains("Operation not permitted"))
            || l.starts_with("Bootstrap failed: 5:")
            || l.starts_with("Load failed: 5:")
            || l.starts_with("Unload failed: 5:")
            || (l.starts_with("Failed to connect to bus:")
                && (l.contains("Permission denied") || l.contains("Operation not permitted")))
    })
}

fn signal_denied(out: &str) -> bool {
    out.lines().any(|line| {
        let l = line.trim();
        l.ends_with("Operation not permitted")
            && (l.starts_with("kill: ")
                || l.starts_with("pkill: ")
                || l.starts_with("killall: ")
                || l.contains(": kill: ")
                || l.contains(": pkill: ")
                || l.contains(": killall: "))
    })
}

fn ps_denied(out: &str) -> bool {
    out.lines().any(|line| {
        let l = line.trim();
        l == "/bin/ps: Operation not permitted"
            || l.ends_with(": /bin/ps: Operation not permitted")
            || l.ends_with(": ps: Operation not permitted")
    })
}

/// Git's errors when the gitdir a `.git` file names can't be read.
fn git_failed(out: &str) -> bool {
    out.contains("gitfile does not point to a valid repository") || out.contains("not a git repository")
}

/// The gitdir of the linked worktree `cwd` is in: the nearest `.git` above it
/// is a file whose `gitdir:` names `<common>/worktrees/<name>`. A directory
/// (an ordinary repository) or any other pointer (a submodule) is `None`.
fn linked_git_dir(cwd: &Path) -> Option<PathBuf> {
    let (root, dotgit) =
        cwd.ancestors().map(|dir| (dir, dir.join(".git"))).find(|(_, dotgit)| dotgit.symlink_metadata().is_ok())?;
    if !dotgit.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut raw = String::new();
    std::fs::File::open(&dotgit).ok()?.take(8192).read_to_string(&mut raw).ok()?;
    let target = raw.lines().next()?.strip_prefix("gitdir: ")?.trim();
    let git_dir = root.join(target);
    let in_worktrees = git_dir.parent().and_then(Path::file_name).is_some_and(|name| name == "worktrees");
    in_worktrees.then_some(git_dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A source repository's `.git` and a linked worktree beside it, laid out
    /// by hand: only the worktree's `.git` file matters to the hint.
    fn layout(name: &str, gitdir: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("construct-shell-exit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("worker/src")).unwrap();
        std::fs::create_dir_all(base.join("source/.git/worktrees/worker")).unwrap();
        std::fs::write(base.join("worker/.git"), format!("gitdir: {gitdir}\n")).unwrap();
        base
    }

    struct Names;
    impl crate::tools::ToolSource for Names {
        fn tools(
            &self,
            _: &crate::config::ToolsConfig,
            _: &crate::tools::Deck,
            _: &crate::jobs::Jobs,
        ) -> anyhow::Result<Vec<std::sync::Arc<dyn crate::tools::Tool>>> {
            Ok(vec![])
        }
        fn worktree_note(&self, git_dir: &Path, _deck: &Deck) -> Option<String> {
            Some(format!("\n[a source's note for {}]", git_dir.display()))
        }
    }

    fn sandboxed(work: &Path) -> Policy {
        Policy { read: vec![Policy::real(work)], write: vec![Policy::real(work)], ..Policy::default() }
    }

    #[test]
    fn a_linked_worktree_out_of_reach_gets_the_sources_note() {
        let base = layout("linked", "../source/.git/worktrees/worker");
        let linked = base.join("worker");
        let out = "fatal: gitfile does not point to a valid repository: worker/.git\n[exit 128]";
        let sources = ToolSources::default().with(Names);
        let deck = Deck::default();
        let note = hint(&sandboxed(&linked), &linked.join("src"), &sources, &deck, out);
        assert!(note.contains("a source's note"), "{note}");
        // With no source to name tools that work there, the failure is as any other.
        assert_eq!(hint(&sandboxed(&linked), &linked.join("src"), &ToolSources::default(), &deck, out), "");
        // Once the repository is readable git works, so there is nothing to say.
        let mut wide = sandboxed(&linked);
        wide.read.push(Policy::real(&base));
        assert_eq!(hint(&wide, &linked, &sources, &deck, out), "");
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn other_failures_keep_their_notes() {
        // A submodule's pointer is not a linked worktree.
        let base = layout("other", "../source/.git/modules/worker");
        let linked = base.join("worker");
        let policy = sandboxed(&linked);
        let deck = Deck::default();
        assert_eq!(hint(&policy, &linked, &ToolSources::default(), &deck, "fatal: not a git repository"), "");
        assert_eq!(
            hint(&policy, &linked, &ToolSources::default(), &deck, "cat: /etc/shadow: Permission denied"),
            DENIED
        );
        // brew's advice to take ownership gets a note that names no command.
        let brew = "Error: The following directories are not writable by your user:\n/opt/homebrew/Cellar\n\n\
                    You should change the ownership of these directories to your user.\n  \
                    sudo chown -R $(whoami) /opt/homebrew/Cellar";
        let note = hint(&policy, &linked, &ToolSources::default(), &deck, brew);
        assert_eq!(note, NOT_OWNERSHIP);
        assert!(note.contains("not file ownership") && !note.contains("chown") && !note.contains("sudo"), "{note}");
        let off = Policy { off: true, ..Policy::default() };
        assert_eq!(hint(&off, &linked, &ToolSources::default(), &deck, "Permission denied"), "");
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn non_filesystem_sandbox_denials_get_specific_hints() {
        let policy = Policy { read: vec!["/work".into()], write: vec!["/work".into()], ..Policy::default() };
        let sources = ToolSources::default();
        let deck = Deck::default();
        let cwd = Path::new("/work");

        for out in [
            "Could not kickstart service \"construct.hub.abc\": 1: Operation not permitted",
            "Boot-out failed: 1: Operation not permitted",
            "Bootstrap failed: 5: Input/output error\nTry re-running the command as root for richer errors.",
            "Failed to connect to bus: Permission denied",
        ] {
            let note = hint(&policy, cwd, &sources, &deck, out);
            assert_eq!(note, SERVICE_DENIED, "{out}");
            assert_eq!(non_fs_hint(&policy, out), Some(SERVICE_DENIED), "{out}");
            assert_eq!(kind(&note), Hint::Other);
        }

        let kill_out = "/bin/bash: line 1: kill: (31861) - Operation not permitted";
        assert_eq!(hint(&policy, cwd, &sources, &deck, kill_out), SIGNAL_DENIED);
        assert_eq!(non_fs_hint(&policy, kill_out), Some(SIGNAL_DENIED));

        let ps_out = "/bin/bash: line 1: /bin/ps: Operation not permitted";
        let ps_note = hint(&policy, cwd, &sources, &deck, ps_out);
        assert_eq!(ps_note, PS_DENIED);
        assert_eq!(kind(&ps_note), Hint::None);
        assert_eq!(non_fs_hint(&policy, ps_out), Some(PS_DENIED));

        // A DNS failure is the sandbox's doing only when it blocks the network.
        let dns = "curl: (6) Could not resolve host: example.com";
        assert_eq!(non_fs_hint(&policy, dns), None);
        let offline = Policy { no_network: true, ..policy.clone() };
        assert_eq!(non_fs_hint(&offline, dns), Some(NETWORK_DENIED));
        assert_eq!(kind(NETWORK_DENIED), Hint::None);
        assert_eq!(kind(DENIED), Hint::Path);

        // Reading or grepping source code that mentions these strings must not false-match.
        assert_eq!(non_fs_hint(&policy, "exit.rs:78: l.starts_with(\"Bootstrap failed: 5:\")"), None);
        assert_eq!(non_fs_hint(&policy, "const X: &str = \"/bin/ps: Operation not permitted\";"), None);
        assert_eq!(non_fs_hint(&Policy { off: true, ..policy }, ps_out), None);
    }
}
