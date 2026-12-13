//! Git Smart-HTTP pkt-line parsing, advertised ref inspection, and config-free
//! fast-forward verification (#496, ADR 0086).
//!
//! The design choice: every security decision for `git push` is made from the
//! wire bytes of `git-receive-pack` and upstream's `info/refs` advertisement.
//! Fast-forward ancestry is checked in a throwaway bare gitdir whose `objects`
//! symlinks the workspace's object store and whose `config` is empty, so host
//! `git` never reads `.git/config` or executes hooks.

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TMP: AtomicU64 = AtomicU64::new(1);

/// One ref update command parsed from a `git-receive-pack` request body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefUpdate {
    pub old_oid: String,
    pub new_oid: String,
    pub refname: String,
}

/// Refs and default branch learned from upstream's `info/refs?service=git-receive-pack`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AdvertisedRefs {
    /// Full ref name of `HEAD` (e.g. `"refs/heads/main"`), if advertised via `symref=HEAD:...`.
    pub default_branch: Option<String>,
    /// Map of full refname -> current upstream OID.
    pub refs: BTreeMap<String, String>,
}

/// Outcome of classifying a `git-receive-pack` push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushClass {
    /// `Some(reason)` when any ref update is dangerous (`once_only`, never grantable).
    pub dangerous: Option<&'static str>,
    /// Human-readable one-line summary per ref update for the permission panel.
    pub summary: Vec<String>,
    /// Compact scope label shown in the panel (e.g. `"owner/repo:feature/x"`).
    pub scope: String,
    /// Branch names being pushed (without `refs/heads/`), for branch-pattern grants.
    pub branches: Vec<String>,
}

/// True when `oid` is the all-zeros null OID (ref creation or deletion).
pub fn is_zero_oid(oid: &str) -> bool {
    !oid.is_empty() && oid.bytes().all(|b| b == b'0')
}

fn is_valid_oid(oid: &str) -> bool {
    matches!(oid.len(), 40 | 64) && oid.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Parse pkt-line ref-update commands at the start of a `git-receive-pack` body.
pub fn parse_receive_pack(body: &[u8]) -> Result<Vec<RefUpdate>, String> {
    let mut pos = 0usize;
    let mut updates = Vec::new();
    loop {
        let len_hex = body.get(pos..pos + 4).ok_or("truncated pkt-line header")?;
        let len_str = std::str::from_utf8(len_hex).map_err(|_| "non-utf8 pkt-line length")?;
        let len = usize::from_str_radix(len_str, 16).map_err(|_| format!("invalid pkt-line length {len_str:?}"))?;
        if len == 0 {
            break;
        }
        if len < 4 || pos + len > body.len() {
            return Err("malformed or truncated pkt-line payload".into());
        }
        let payload = &body[pos + 4..pos + len];
        pos += len;
        let line = payload.split(|&b| b == 0).next().unwrap_or(payload);
        let text = std::str::from_utf8(line).map_err(|_| "non-utf8 ref update line")?.trim_end_matches(['\r', '\n']);
        let mut parts = text.split(' ');
        let (Some(old), Some(new), Some(refname), None) = (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(format!("malformed ref update command: {text:?}"));
        };
        if !is_valid_oid(old) || !is_valid_oid(new) || !refname.starts_with("refs/") {
            return Err(format!("invalid ref update: {text:?}"));
        }
        updates.push(RefUpdate { old_oid: old.to_string(), new_oid: new.to_string(), refname: refname.to_string() });
    }
    if updates.is_empty() {
        return Err("empty git-receive-pack command list".into());
    }
    Ok(updates)
}

/// Parse upstream's `info/refs?service=git-receive-pack` response for `HEAD`
/// symref and advertised ref OIDs.
pub fn parse_info_refs(body: &[u8]) -> AdvertisedRefs {
    let mut out = AdvertisedRefs::default();
    let mut pos = 0usize;
    while let Some(hdr) = body.get(pos..pos + 4) {
        let Ok(len_str) = std::str::from_utf8(hdr) else { break };
        let Ok(len) = usize::from_str_radix(len_str, 16) else { break };
        if len == 0 {
            pos += 4;
            continue;
        }
        if len < 4 || pos + len > body.len() {
            break;
        }
        let payload = &body[pos + 4..pos + len];
        pos += len;
        if payload.starts_with(b"#") {
            continue;
        }
        let mut nul = payload.splitn(2, |&b| b == 0);
        let head = nul.next().unwrap_or_default();
        if let Some(caps) = nul.next()
            && let Ok(caps_str) = std::str::from_utf8(caps)
        {
            for tok in caps_str.split_whitespace() {
                if let Some(target) = tok.strip_prefix("symref=HEAD:")
                    && target.starts_with("refs/heads/")
                {
                    out.default_branch = Some(target.to_string());
                }
            }
        }
        if let Ok(line) = std::str::from_utf8(head) {
            let line = line.trim_end_matches(['\r', '\n']);
            if let Some((oid, refname)) = line.split_once(' ')
                && is_valid_oid(oid)
                && refname.starts_with("refs/")
            {
                out.refs.insert(refname.to_string(), oid.to_string());
            }
        }
    }
    out
}

/// Classify a push against upstream's advertised default branch and verified
/// fast-forward ancestry in the workspace's object store.
pub fn classify_push(
    repo: &str,
    updates: &[RefUpdate],
    advertised: Option<&AdvertisedRefs>,
    workspace: &Path,
    scratch_root: &Path,
) -> PushClass {
    let default_ref = advertised.and_then(|a| a.default_branch.as_deref());
    let mut dangerous: Option<&'static str> = None;
    let mut summary = Vec::new();
    let mut branches = Vec::new();

    for u in updates {
        let short_old = u.old_oid.get(..8).unwrap_or(&u.old_oid);
        let short_new = u.new_oid.get(..8).unwrap_or(&u.new_oid);
        let is_default = match default_ref {
            Some(def) => u.refname == def,
            None => matches!(u.refname.as_str(), "refs/heads/main" | "refs/heads/master"),
        };

        let kind = if is_zero_oid(&u.new_oid) {
            dangerous.get_or_insert("deletes a remote ref");
            format!("DELETE {} (was {short_old})", u.refname)
        } else if is_default {
            dangerous.get_or_insert("pushes to the default branch");
            if is_zero_oid(&u.old_oid) {
                format!("CREATE {} -> {short_new} (default branch)", u.refname)
            } else {
                format!("UPDATE {} {short_old}..{short_new} (default branch)", u.refname)
            }
        } else if let Some(tag) = u.refname.strip_prefix("refs/tags/") {
            if is_zero_oid(&u.old_oid) {
                format!("CREATE tag {tag} -> {short_new}")
            } else {
                dangerous.get_or_insert("overwrites an existing remote tag");
                format!("OVERWRITE tag {tag} {short_old} -> {short_new}")
            }
        } else if let Some(branch) = u.refname.strip_prefix("refs/heads/") {
            branches.push(branch.to_string());
            if is_zero_oid(&u.old_oid) {
                format!("CREATE branch {branch} -> {short_new}")
            } else if is_fast_forward(workspace, scratch_root, &u.old_oid, &u.new_oid) {
                format!("PUSH branch {branch} {short_old}..{short_new} (fast-forward)")
            } else {
                dangerous.get_or_insert("force push or non-fast-forward update");
                format!("FORCE PUSH branch {branch} {short_old} -> {short_new}")
            }
        } else {
            dangerous.get_or_insert("updates a non-branch ref");
            format!("UPDATE {} {short_old} -> {short_new}", u.refname)
        };
        summary.push(kind);
    }

    let scope = match branches.as_slice() {
        [only] if updates.len() == 1 => format!("{repo}:{only}"),
        _ => repo.to_string(),
    };
    PushClass { dangerous, summary, scope, branches }
}

/// Check whether `old_oid` is an ancestor of `new_oid` using a throwaway bare
/// gitdir that symlinks only `<workspace_git_dir>/objects` and has an empty
/// `config` file (never reads `.git/config` or runs hooks). Fails closed.
pub fn is_fast_forward(workspace: &Path, scratch_root: &Path, old_oid: &str, new_oid: &str) -> bool {
    if !is_valid_oid(old_oid) || !is_valid_oid(new_oid) {
        return false;
    }
    let Some(objects_dir) = find_objects_dir(workspace) else { return false };
    let id = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let tmp = scratch_root.join(format!("git-ff-{}-{}-{id}", std::process::id(), crate::clock::now_nanos()));
    let _cleanup = Cleanup(tmp.clone());
    if std::fs::create_dir_all(tmp.join("refs")).is_err() {
        return false;
    }
    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o700));
    let config = if old_oid.len() == 64 {
        "[core]\n\trepositoryformatversion = 1\n\tbare = true\n[extensions]\n\tobjectformat = sha256\n"
    } else {
        "[core]\n\trepositoryformatversion = 0\n\tbare = true\n"
    };
    if std::fs::write(tmp.join("HEAD"), "ref: refs/heads/invalid\n").is_err()
        || std::fs::write(tmp.join("config"), config).is_err()
        || std::os::unix::fs::symlink(&objects_dir, tmp.join("objects")).is_err()
    {
        return false;
    }
    Command::new("git")
        .arg("--git-dir")
        .arg(&tmp)
        .args(["merge-base", "--is-ancestor", old_oid, new_oid])
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn find_objects_dir(cwd: &Path) -> Option<PathBuf> {
    for dir in cwd.ancestors() {
        let dot_git = dir.join(".git");
        if dot_git.is_dir() {
            let objects = dot_git.join("objects");
            if objects.is_dir() {
                return objects.canonicalize().ok();
            }
        } else if dot_git.is_file()
            && let Ok(content) = std::fs::read_to_string(&dot_git)
            && let Some(raw) = content.lines().next().and_then(|l| l.strip_prefix("gitdir:"))
        {
            let git_dir = dir.join(raw.trim());
            let common = std::fs::read_to_string(git_dir.join("commondir"))
                .ok()
                .map(|c| git_dir.join(c.trim()))
                .unwrap_or(git_dir);
            let objects = common.join("objects");
            if objects.is_dir() {
                return objects.canonicalize().ok();
            }
        }
    }
    None
}

struct Cleanup(PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkt(line: &str) -> Vec<u8> {
        format!("{:04x}{line}", line.len() + 4).into_bytes()
    }

    #[test]
    fn parses_receive_pack_commands_and_capabilities() {
        let old = "0".repeat(40);
        let new = "a".repeat(40);
        let mut body = pkt(&format!("{old} {new} refs/heads/feature/x\0report-status side-band-64k\n"));
        body.extend_from_slice(b"0000PACK...");
        let updates = parse_receive_pack(&body).unwrap();
        assert_eq!(updates, vec![RefUpdate { old_oid: old, new_oid: new, refname: "refs/heads/feature/x".into() }]);
    }

    #[test]
    fn parses_info_refs_default_branch_and_oids() {
        let sha = "b".repeat(40);
        let mut body = pkt("# service=git-receive-pack\n");
        body.extend_from_slice(b"0000");
        body.extend_from_slice(&pkt(&format!("{sha} refs/heads/trunk\0report-status symref=HEAD:refs/heads/trunk\n")));
        body.extend_from_slice(b"0000");
        let adv = parse_info_refs(&body);
        assert_eq!(adv.default_branch.as_deref(), Some("refs/heads/trunk"));
        assert_eq!(adv.refs.get("refs/heads/trunk").map(String::as_str), Some(sha.as_str()));
    }

    #[test]
    fn classifies_new_branch_default_branch_and_deletion() {
        let zero = "0".repeat(40);
        let sha = "c".repeat(40);
        let adv = AdvertisedRefs { default_branch: Some("refs/heads/main".into()), refs: BTreeMap::new() };
        let tmp = std::env::temp_dir();

        let feature = classify_push(
            "o/r",
            &[RefUpdate { old_oid: zero.clone(), new_oid: sha.clone(), refname: "refs/heads/feature/a".into() }],
            Some(&adv),
            &tmp,
            &tmp,
        );
        assert_eq!(feature.dangerous, None);
        assert_eq!(feature.scope, "o/r:feature/a");
        assert_eq!(feature.branches, vec!["feature/a"]);

        let main = classify_push(
            "o/r",
            &[RefUpdate { old_oid: zero.clone(), new_oid: sha.clone(), refname: "refs/heads/main".into() }],
            Some(&adv),
            &tmp,
            &tmp,
        );
        assert!(main.dangerous.is_some());

        let del = classify_push(
            "o/r",
            &[RefUpdate { old_oid: sha, new_oid: zero, refname: "refs/heads/feature/a".into() }],
            Some(&adv),
            &tmp,
            &tmp,
        );
        assert!(del.dangerous.is_some());
    }
}
