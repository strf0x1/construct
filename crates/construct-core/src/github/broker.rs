//! Host-side Unix socket listener and approval gate for one shell call (#496).
//!
//! The design choice: each shell call binds its own `0600` Unix socket inside
//! `$TMPDIR`, handles concurrent `gh` invocations, pauses the caller's timeout
//! while a permission prompt is open, and delegates execution to `exec`.

use super::Session;
use super::classify::{self, Class};
use super::exec;
use super::protocol::{self, Request, Response};
use crate::config::GithubMode;
use crate::permission::{OperationAsk, Perms};
use crate::sandbox::Policy;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::watch;

static NEXT_SOCK: AtomicU64 = AtomicU64::new(1);

/// Extra environment variables for `[github] mode = "direct"`.
pub struct DirectEnv {
    pub token: Option<String>,
    pub config_dir: PathBuf,
}

/// Prepare `GH_TOKEN` (if resolvable) and an isolated `GH_CONFIG_DIR` inside
/// `$TMPDIR` for `[github] mode = "direct"` so native `gh` works without
/// `~/.config/gh` even when unauthenticated.
pub fn prepare_direct(session: &Session, policy: &Policy) -> DirectEnv {
    let config_dir = policy.tmp.join("gh-direct-config");
    let _ = std::fs::create_dir_all(&config_dir);
    let token = session.resolve_token(policy).ok();
    DirectEnv { token, config_dir }
}

/// Live host-side broker bound to one `bash` call. Dropping it stops the accept
/// loop and removes the per-call socket file.
pub struct CallBroker {
    shims_dir: PathBuf,
    socket_path: PathBuf,
    shim_target: PathBuf,
    task: tokio::task::JoinHandle<()>,
}

impl CallBroker {
    /// Start a broker for one shell call when `[github]` is `broker` or `read-only`
    /// and the sandbox has network access. Returns `Ok(None)` otherwise.
    #[expect(clippy::too_many_arguments, reason = "internal call-scoped broker wiring")]
    pub fn start(
        session: Arc<Session>,
        perms: Arc<Perms>,
        policy: &Policy,
        scratch_root: PathBuf,
        cancel: watch::Receiver<bool>,
        pause: watch::Sender<bool>,
        asking: Arc<AtomicUsize>,
        interactive: bool,
    ) -> Result<Option<Self>, String> {
        if !matches!(session.mode(), GithubMode::Broker | GithubMode::ReadOnly) || policy.no_network {
            return Ok(None);
        }
        let exe = std::env::current_exe().map_err(|e| format!("construct github broker: current_exe: {e}"))?;
        let shim_target = exe.canonicalize().unwrap_or(exe);
        if !shim_target.is_file() {
            return Ok(None);
        }
        let shims_dir = policy.tmp.join("gh-shims");
        ensure_shim(&shims_dir, &shim_target)?;

        let id = NEXT_SOCK.fetch_add(1, Ordering::Relaxed);
        let socket_path = policy.tmp.join(format!("gh-{}-{id}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket_path);
        let listener = UnixListener::bind(&socket_path)
            .map_err(|e| format!("construct github broker: bind {}: {e}", socket_path.display()))?;
        let _ = std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600));

        let ctx = Arc::new(BrokerCtx {
            session,
            perms,
            policy: policy.clone(),
            scratch_root,
            cancel,
            pause,
            asking,
            interactive,
        });
        let task = tokio::spawn(accept_loop(listener, ctx));
        Ok(Some(Self { shims_dir, socket_path, shim_target, task }))
    }

    /// Directory containing the `gh` symlink to prepend to sandbox `PATH`.
    pub fn shims_dir(&self) -> &Path {
        &self.shims_dir
    }

    /// Socket path to expose via `CONSTRUCT_GH_BROKER`.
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
    session: Arc<Session>,
    perms: Arc<Perms>,
    policy: Policy,
    scratch_root: PathBuf,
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
        Err(e) => Response::error(format!("construct github broker: bad request: {e}")),
    };
    let _ = protocol::write_async(&mut stream, &resp).await;
}

async fn handle_request(ctx: &BrokerCtx, req: Request) -> Response {
    let parsed = classify::parse(&req.argv, req.gh_repo.as_deref());
    if let Class::Refused(why) = parsed.class {
        return Response::error(format!("construct github broker: {why}"));
    }

    let target_repo = parsed.explicit_repo.clone().or_else(|| ctx.session.default_repo().map(str::to_string));
    if parsed.needs_repo && target_repo.is_none() {
        return Response::error(
            "construct github broker: no GitHub repository found; pass `--repo owner/repo` or configure [github] repos",
        );
    }
    if let Some(repo) = target_repo.as_deref()
        && !ctx.session.is_repo_allowed(repo)
    {
        let allowed = ctx.session.allowed_repos().join(", ");
        return Response::error(format!(
            "construct github broker: repository {repo:?} is not in [github] repos allowlist ({allowed})"
        ));
    }

    for fa in &parsed.file_args {
        if !req.files.iter().any(|f| f.arg_index == fa.arg_index) {
            return Response::error(format!(
                "construct github broker: file argument {:?} must be read inside the sandbox",
                fa.path
            ));
        }
    }

    match &parsed.class {
        Class::Refused(_) => unreachable!(),
        Class::Read => {}
        Class::Write { operation } | Class::Dangerous { operation, .. } => {
            if ctx.session.mode() == GithubMode::ReadOnly {
                return Response::error(
                    "construct github broker: write operations are disabled ([github] mode = \"read-only\")",
                );
            }
            let dangerous = matches!(&parsed.class, Class::Dangerous { .. });
            let scope = target_repo.clone().unwrap_or_else(|| "github.com".into());
            let grant_key = (!dangerous).then(|| format!("gh:write:{}", scope.to_ascii_lowercase()));
            let approved = if !ctx.interactive {
                !dangerous
                    && grant_key.as_deref().is_some_and(|k| ctx.perms.has_scoped_operation_grant(k, operation, &scope))
            } else {
                let ask = OperationAsk {
                    operation: operation.clone(),
                    scope: scope.clone(),
                    detail: format_detail(&req, target_repo.as_deref(), &parsed.class),
                    headline: Some(if dangerous {
                        "Dangerous GitHub operation (requires approval every time):".into()
                    } else {
                        "GitHub write through the host broker (token stays outside the sandbox):".into()
                    }),
                    grant_key,
                    persist: !dangerous,
                    once_only: dangerous,
                    ..Default::default()
                };
                let _pause = PauseGuard::enter(ctx);
                ctx.perms.operation(ask, ctx.cancel.clone()).await
            };
            if !approved {
                return Response::error(format!("construct github broker: {operation} on {scope} was not approved"));
            }
        }
    }

    exec::run_gh(
        &ctx.session,
        &ctx.policy,
        &ctx.scratch_root,
        &req,
        &parsed,
        target_repo.as_deref(),
        ctx.cancel.clone(),
    )
    .await
}

fn format_detail(req: &Request, repo: Option<&str>, class: &Class) -> String {
    let mut lines = vec![format!("Command: gh {}", req.argv.join(" "))];
    if let Some(r) = repo {
        lines.push(format!("Repository: {r}"));
    }
    if let Class::Dangerous { reason, .. } = class {
        lines.push(format!("Risk: {reason}"));
    }
    for f in &req.files {
        let preview = String::from_utf8_lossy(&f.bytes);
        let snippet: String = preview.chars().take(400).collect();
        lines.push(format!("Attached file {} ({} bytes):\n{snippet}", f.name, f.bytes.len()));
    }
    lines.join("\n")
}

fn ensure_shim(shims_dir: &Path, target: &Path) -> Result<(), String> {
    std::fs::create_dir_all(shims_dir)
        .map_err(|e| format!("construct github broker: mkdir {}: {e}", shims_dir.display()))?;
    let link = shims_dir.join("gh");
    if std::fs::read_link(&link).ok().as_deref() == Some(target) {
        return Ok(());
    }
    let _ = std::fs::remove_file(&link);
    std::os::unix::fs::symlink(target, &link)
        .map_err(|e| format!("construct github broker: symlink {}: {e}", link.display()))
}
