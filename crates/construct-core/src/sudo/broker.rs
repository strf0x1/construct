//! Host-side Unix socket listener and TUI password loop for one shell call
//! (#519, ADR 0091).
//!
//! The design choice: each shell call binds its own `0600` Unix socket in
//! `$TMPDIR`, symlinks `sudo` and `sudoedit` into `$TMPDIR/sudo-shims`,
//! pauses the caller's `PauseableTimer` while the TUI password modal is open,
//! refuses non-TUI sessions cleanly, retries wrong passwords up to 3 attempts,
//! and scrubs all attempted passwords from stdout/stderr before returning.

use super::exec::{self, Attempt};
use super::parse;
use super::protocol::{self, Request, Response};
use super::{MAX_ATTEMPTS, RETRY_NOTICE, host_sudo_bin, redact};
use crate::permission::{Perms, SecretReply, SudoAsk};
use crate::sandbox::Policy;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::watch;
use zeroize::Zeroizing;

static NEXT_SOCK: AtomicU64 = AtomicU64::new(1);

/// Live host-side sudo broker bound to one `bash` call. Dropping it stops the
/// accept loop and removes the per-call socket file.
pub struct CallBroker {
    shims_dir: PathBuf,
    socket_path: PathBuf,
    shim_target: PathBuf,
    task: tokio::task::JoinHandle<()>,
}

impl CallBroker {
    /// Start a sudo broker for one shell call. Returns `Ok(None)` only when
    /// `$TMPDIR` or `current_exe()` is unavailable.
    pub fn start(
        perms: Arc<Perms>,
        policy: &Policy,
        cancel: watch::Receiver<bool>,
        pause: watch::Sender<bool>,
        asking: Arc<AtomicUsize>,
        interactive: bool,
    ) -> Result<Option<Self>, String> {
        if policy.tmp.as_os_str().is_empty() {
            return Ok(None);
        }
        let exe = std::env::current_exe().map_err(|e| format!("construct sudo broker: current_exe: {e}"))?;
        let shim_target = exe.canonicalize().unwrap_or(exe);
        if !shim_target.is_file() {
            return Ok(None);
        }
        let shims_dir = policy.tmp.join("sudo-shims");
        ensure_shims(&shims_dir, &shim_target)?;

        let id = NEXT_SOCK.fetch_add(1, Ordering::Relaxed);
        let socket_path = policy.tmp.join(format!("sudo-{}-{id}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket_path);
        let listener = UnixListener::bind(&socket_path)
            .map_err(|e| format!("construct sudo broker: bind {}: {e}", socket_path.display()))?;
        let _ = std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600));

        let ctx = Arc::new(BrokerCtx { perms, policy: policy.clone(), cancel, pause, asking, interactive });
        let task = tokio::spawn(accept_loop(listener, ctx));
        Ok(Some(Self { shims_dir, socket_path, shim_target, task }))
    }

    /// Directory containing the `sudo` / `sudoedit` symlinks to prepend to `PATH`.
    pub fn shims_dir(&self) -> &Path {
        &self.shims_dir
    }

    /// Socket path to expose via `CONSTRUCT_SUDO_BROKER`.
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Canonicalized construct executable path to grant read+exec in the sandbox.
    pub fn shim_target(&self) -> &Path {
        &self.shim_target
    }
}

impl Drop for CallBroker {
    fn drop(&mut self) {
        self.task.abort();
        let _ = std::fs::remove_file(&self.socket_path);
    }
}

struct BrokerCtx {
    perms: Arc<Perms>,
    policy: Policy,
    cancel: watch::Receiver<bool>,
    pause: watch::Sender<bool>,
    asking: Arc<AtomicUsize>,
    interactive: bool,
}

struct PauseGuard<'a>(&'a BrokerCtx);

impl<'a> PauseGuard<'a> {
    fn enter(ctx: &'a BrokerCtx) -> Self {
        if ctx.asking.fetch_add(1, Ordering::SeqCst) == 0 {
            ctx.pause.send_replace(true);
        }
        Self(ctx)
    }
}

impl Drop for PauseGuard<'_> {
    fn drop(&mut self) {
        if self.0.asking.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.pause.send_replace(false);
        }
    }
}

async fn accept_loop(listener: UnixListener, ctx: Arc<BrokerCtx>) {
    loop {
        let Ok((stream, _)) = listener.accept().await else { break };
        let ctx = ctx.clone();
        tokio::spawn(async move {
            handle_conn(stream, ctx).await;
        });
    }
}

async fn handle_conn(mut stream: UnixStream, ctx: Arc<BrokerCtx>) {
    let resp = match protocol::read_async::<_, Request>(&mut stream).await {
        Ok(req) => handle_request(&ctx, req).await,
        Err(e) => Response::error(format!("construct sudo broker: bad request: {e}")),
    };
    let _ = protocol::write_async(&mut stream, &resp).await;
}

async fn handle_request(ctx: &BrokerCtx, req: Request) -> Response {
    let parsed = match parse::parse(&req.program, &req.argv) {
        Ok(p) => p,
        Err(why) => return Response::error(why),
    };

    if !ctx.interactive || !ctx.perms.supports_sudo() {
        return Response::error(
            "construct sudo broker: `sudo` requires an interactive local TUI session (refused in headless, wake, background, or ACP/remote peer sessions)",
        );
    }

    let sudo_bin = match host_sudo_bin(&ctx.policy) {
        Ok(p) => p,
        Err(e) => return Response::error(e),
    };

    let cwd_path = Path::new(&req.cwd);
    if !cwd_path.is_dir() {
        return Response::error(format!("construct sudo broker: working directory does not exist: {}", req.cwd));
    }
    let cwd = cwd_path.canonicalize().unwrap_or_else(|_| cwd_path.to_path_buf());
    let cwd_display = cwd.display().to_string();

    let scope = parsed.target_user.as_deref().unwrap_or("root");
    let audit_detail = format!("cwd={cwd_display} argv={:?}", req.argv);

    let mut attempted: Vec<Zeroizing<String>> = Vec::new();
    let mut notice: Option<String> = None;

    for attempt in 1..=MAX_ATTEMPTS {
        let ask = SudoAsk {
            argv: req.argv.clone(),
            command: parsed.command.clone(),
            target_user: parsed.target_user.clone(),
            target_group: parsed.target_group.clone(),
            cwd: cwd_display.clone(),
            attempt,
            max_attempts: MAX_ATTEMPTS,
            notice: notice.clone(),
        };

        let reply = {
            let _pause = PauseGuard::enter(ctx);
            ctx.perms.ask_sudo(ask, ctx.cancel.clone()).await
        };

        let password = match reply {
            SecretReply::Secret(pw) => pw,
            SecretReply::Denied => {
                ctx.perms.record_sudo(scope, &audit_detail, "deny", None);
                return Response::error("construct sudo broker: sudo was denied by the user");
            }
            SecretReply::Cancelled => {
                ctx.perms.record_sudo(scope, &audit_detail, "cancelled", None);
                return Response::error("construct sudo broker: cancelled");
            }
            SecretReply::Unsupported => {
                ctx.perms.record_sudo(scope, &audit_detail, "refused", Some("non-interactive".into()));
                return Response::error(
                    "construct sudo broker: `sudo` requires an interactive local TUI session (refused in headless, wake, background, or ACP/remote peer sessions)",
                );
            }
        };

        let outcome = exec::run_attempt(&sudo_bin, &cwd, &parsed, &password, &req.stdin, ctx.cancel.clone()).await;
        attempted.push(password);

        match outcome {
            Attempt::AuthFailed => {
                if attempt == MAX_ATTEMPTS {
                    ctx.perms.record_sudo(scope, &audit_detail, "auth_failed", Some("max attempts exceeded".into()));
                    return Response::error(format!(
                        "construct sudo broker: authentication failed after {MAX_ATTEMPTS} attempts"
                    ));
                }
                notice = Some(RETRY_NOTICE.to_string());
            }
            Attempt::Cancelled => {
                // The turn was cancelled mid-command: the audit row must say
                // "cancelled", not "once", so the record matches what ran.
                ctx.perms.record_sudo(scope, &audit_detail, "cancelled", None);
                return Response::error("construct sudo broker: cancelled");
            }
            Attempt::Finished(resp) => {
                ctx.perms.record_sudo(scope, &audit_detail, "once", None);
                return Response {
                    stdout: redact(&resp.stdout, &attempted),
                    stderr: redact(&resp.stderr, &attempted),
                    exit: resp.exit,
                };
            }
        }
    }

    Response::error(format!("construct sudo broker: authentication failed after {MAX_ATTEMPTS} attempts"))
}

fn ensure_shims(shims_dir: &Path, target: &Path) -> Result<(), String> {
    std::fs::create_dir_all(shims_dir)
        .map_err(|e| format!("construct sudo broker: mkdir {}: {e}", shims_dir.display()))?;
    for name in ["sudo", "sudoedit"] {
        let link = shims_dir.join(name);
        if std::fs::read_link(&link).ok().as_deref() == Some(target) {
            continue;
        }
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(target, &link)
            .map_err(|e| format!("construct sudo broker: symlink {}: {e}", link.display()))?;
    }
    Ok(())
}
