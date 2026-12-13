//! Host-side execution of one approved `gh` invocation in an isolated scratch
//! directory (#496, ADR 0086).
//!
//! The design choice: host `gh` never runs in the agent-writable workspace,
//! never reads host files named by the sandbox (only copies written into the
//! scratch dir), receives a clean environment with `GH_TOKEN` and an isolated
//! `GH_CONFIG_DIR`, and has both stdout and stderr redacted before returning.

use super::classify::Parsed;
use super::protocol::{Request, Response};
use super::{Session, host_gh_bin, redact};
use crate::sandbox::Policy;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;

static NEXT_RUN: AtomicU64 = AtomicU64::new(1);

pub(super) async fn run_gh(
    session: &Session,
    policy: &Policy,
    scratch_root: &Path,
    req: &Request,
    parsed: &Parsed,
    target_repo: Option<&str>,
    mut cancel: watch::Receiver<bool>,
) -> Response {
    let gh = match host_gh_bin(policy) {
        Ok(p) => p,
        Err(e) => return Response::error(e),
    };
    let token = match session.resolve_token(policy) {
        Ok(t) => t,
        Err(e) => return Response::error(e),
    };
    let scratch = match ScratchDir::new(scratch_root) {
        Ok(d) => d,
        Err(e) => return Response::error(e),
    };
    let argv = match build_host_argv(req, parsed, target_repo, scratch.path()) {
        Ok(a) => a,
        Err(e) => return Response::error(e),
    };

    let cfg_dir = scratch.path().join("gh-config");
    let _ = std::fs::create_dir_all(&cfg_dir);
    let mut cmd = tokio::process::Command::new(&gh);
    cmd.args(&argv)
        .current_dir(scratch.path())
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("GH_TOKEN", &token)
        .env("GH_CONFIG_DIR", &cfg_dir)
        .env("GH_PROMPT_DISABLED", "1")
        .env("NO_COLOR", "1")
        .kill_on_drop(true)
        .stdin(if req.stdin.is_empty() { Stdio::null() } else { Stdio::piped() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return Response::error(format!("construct github broker: spawn {}: {e}", gh.display())),
    };
    if !req.stdin.is_empty()
        && let Some(mut stdin) = child.stdin.take()
    {
        let _ = stdin.write_all(&req.stdin).await;
    }

    let out = tokio::select! {
        res = child.wait_with_output() => res,
        Ok(_) = cancel.wait_for(|c| *c) => {
            return Response::error("construct github broker: cancelled");
        }
    };
    match out {
        Ok(o) => Response {
            stdout: redact(&o.stdout, &token),
            stderr: redact(&o.stderr, &token),
            exit: o.status.code().unwrap_or(1),
        },
        Err(e) => Response::error(format!("construct github broker: wait {}: {e}", gh.display())),
    }
}

fn build_host_argv(
    req: &Request,
    parsed: &Parsed,
    target_repo: Option<&str>,
    scratch: &Path,
) -> Result<Vec<String>, String> {
    let mut argv = req.argv.clone();
    for (idx, file) in req.files.iter().enumerate() {
        let dest = scratch.join(format!("f{idx}-{}", sanitize_name(&file.name)));
        std::fs::write(&dest, &file.bytes).map_err(|e| format!("construct github broker: stage file: {e}"))?;
        if let Some(slot) = argv.get_mut(file.arg_index) {
            *slot = format!("{}{}", file.prefix, dest.display());
        }
    }
    if argv.first().map(String::as_str) == Some("api")
        && let Some(repo) = target_repo
        && let Some((owner, name)) = repo.split_once('/')
    {
        for a in argv.iter_mut().skip(1) {
            if a.contains("{owner}") || a.contains("{repo}") || a.contains(":owner") || a.contains(":repo") {
                *a =
                    a.replace("{owner}", owner).replace("{repo}", name).replace(":owner", owner).replace(":repo", name);
            }
        }
    }
    if parsed.has_fill
        && let Some((title, body)) = &req.fill_hint
    {
        argv.retain(|a| !matches!(a.as_str(), "--fill" | "--fill-first" | "--fill-verbose" | "-f"));
        if !argv.iter().any(|a| a == "--title" || a == "-t" || a.starts_with("--title=")) {
            insert_before_sep(&mut argv, &["--title", title]);
        }
        if !argv.iter().any(|a| a == "--body" || a == "-b" || a == "--body-file" || a.starts_with("--body=")) {
            insert_before_sep(&mut argv, &["--body", body]);
        }
    }
    if let Some(branch) = &req.branch_hint {
        if parsed.subcommand == "pr create"
            && !argv.iter().any(|a| a == "--head" || a == "-H" || a.starts_with("--head="))
        {
            insert_before_sep(&mut argv, &["--head", branch]);
        } else if matches!(parsed.subcommand.as_str(), "pr view" | "pr checks" | "pr diff") && !parsed.has_target {
            insert_before_sep(&mut argv, &[branch]);
        }
    }
    let has_repo_flag =
        argv.iter().any(|a| a == "-R" || a == "--repo" || a.starts_with("--repo=") || a.starts_with("-R="));
    if parsed.needs_repo
        && !has_repo_flag
        && argv.first().map(String::as_str) != Some("api")
        && let Some(repo) = target_repo
    {
        insert_before_sep(&mut argv, &["--repo", repo]);
    }
    Ok(argv)
}

fn insert_before_sep(argv: &mut Vec<String>, items: &[&str]) {
    let pos = argv.iter().position(|a| a == "--").unwrap_or(argv.len());
    for (offset, item) in items.iter().enumerate() {
        argv.insert(pos + offset, (*item).to_string());
    }
}

fn sanitize_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .take(64)
        .collect();
    if clean.is_empty() || clean == "." || clean == ".." { "input".into() } else { clean }
}

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(root: &Path) -> Result<Self, String> {
        let id = NEXT_RUN.fetch_add(1, Ordering::Relaxed);
        let dir = root.join(format!("gh-run-{}-{}-{id}", std::process::id(), crate::clock::now_nanos()));
        std::fs::create_dir_all(&dir).map_err(|e| format!("construct github broker: scratch dir: {e}"))?;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
