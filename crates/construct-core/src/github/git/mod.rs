//! Loopback Git Smart-HTTP credential proxy (#496, ADR 0086).
//!
//! The design choice: real `git` runs entirely inside Landlock/Seatbelt with
//! `GIT_CONFIG_COUNT` rewriting GitHub HTTPS and SSH URLs to a per-call
//! loopback listener (`http://127.0.0.1:<port>/p/<nonce>/`). The proxy never
//! executes host `git` on `.git/config`, allows `git-upload-pack` reads for
//! allowlisted repos, and parses `git-receive-pack` pkt-lines before forwarding
//! a single byte upstream so branch pushes, default-branch pushes, deletions,
//! and force pushes go through `Perms`.

mod forward;
mod http1;
pub mod pkt;

use super::Session;
use crate::config::GithubMode;
use crate::permission::{OperationAsk, Perms};
use crate::sandbox::Policy;
use forward::{Endpoint, forward, parse_route, upstream_base};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

/// Optional test override replacing `https://github.com` as the Git upstream.
pub const UPSTREAM_ENV: &str = "CONSTRUCT_GIT_UPSTREAM";

static NEXT_NONCE: AtomicU64 = AtomicU64::new(1);

/// Live loopback Git Smart-HTTP proxy bound to one shell call.
pub struct GitProxy {
    port: u16,
    nonce: String,
    task: tokio::task::JoinHandle<()>,
}

impl GitProxy {
    /// Start the loopback Git proxy for one shell call when `[github]` is
    /// `broker` or `read-only` and the sandbox has network access.
    #[expect(clippy::too_many_arguments, reason = "internal call-scoped proxy wiring")]
    pub fn start(
        session: Arc<Session>,
        perms: Arc<Perms>,
        policy: &Policy,
        workspace: PathBuf,
        scratch_root: PathBuf,
        cancel: watch::Receiver<bool>,
        pause: watch::Sender<bool>,
        asking: Arc<AtomicUsize>,
        interactive: bool,
    ) -> Result<Option<Self>, String> {
        if !matches!(session.mode(), GithubMode::Broker | GithubMode::ReadOnly) || policy.no_network {
            return Ok(None);
        }
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("construct git proxy: bind loopback: {e}"))?;
        std_listener.set_nonblocking(true).map_err(|e| format!("construct git proxy: nonblocking: {e}"))?;
        let port = std_listener.local_addr().map_err(|e| format!("construct git proxy: addr: {e}"))?.port();
        let listener = TcpListener::from_std(std_listener).map_err(|e| format!("construct git proxy: tokio: {e}"))?;
        let nonce = random_nonce();
        let upstream = upstream_base();
        let builder = if upstream.starts_with("http://127.0.0.1") || upstream.starts_with("http://[::1]") {
            crate::http::loopback()
        } else {
            crate::http::engine()
        };
        let http = crate::http::build(builder).map_err(|e| format!("construct git proxy: http client: {e:#}"))?;
        let ctx = Arc::new(ProxyCtx {
            nonce: nonce.clone(),
            upstream,
            http,
            session,
            perms,
            policy: policy.clone(),
            workspace,
            scratch_root,
            cancel,
            pause,
            asking,
            interactive,
            advertised: Mutex::new(HashMap::new()),
        });
        let task = tokio::spawn(accept_loop(listener, ctx));
        Ok(Some(Self { port, nonce, task }))
    }

    /// `GIT_CONFIG_*` and `GIT_TERMINAL_PROMPT` env vars redirecting GitHub
    /// HTTPS and SSH URLs to this loopback proxy without touching `.git/config`.
    pub fn env_vars(&self) -> Vec<(String, String)> {
        let base = format!("http://127.0.0.1:{}/p/{}/", self.port, self.nonce);
        git_config_env(&[
            (format!("url.{base}.insteadOf"), "https://github.com/".into()),
            (format!("url.{base}.insteadOf"), "http://github.com/".into()),
            (format!("url.{base}.insteadOf"), "git@github.com:".into()),
            (format!("url.{base}.insteadOf"), "ssh://git@github.com/".into()),
        ])
    }
}

impl Drop for GitProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// `GIT_CONFIG_*` entries for `[github] mode = "direct"` so native `git` can
/// authenticate against GitHub using `$GH_TOKEN` without touching host keychain.
pub fn direct_git_env() -> Vec<(String, String)> {
    git_config_env(&[
        (
            "credential.https://github.com.helper".into(),
            "!f() { printf 'username=x-access-token\\npassword=%s\\n' \"$GH_TOKEN\"; }; f".into(),
        ),
        ("url.https://github.com/.insteadOf".into(), "git@github.com:".into()),
    ])
}

fn git_config_env(pairs: &[(String, String)]) -> Vec<(String, String)> {
    let existing: usize = std::env::var("GIT_CONFIG_COUNT").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    let mut env = vec![
        ("GIT_TERMINAL_PROMPT".into(), "0".into()),
        ("GIT_CONFIG_COUNT".into(), (existing + pairs.len()).to_string()),
    ];
    for (offset, (k, v)) in pairs.iter().enumerate() {
        let idx = existing + offset;
        env.push((format!("GIT_CONFIG_KEY_{idx}"), k.clone()));
        env.push((format!("GIT_CONFIG_VALUE_{idx}"), v.clone()));
    }
    env
}

pub(super) struct ProxyCtx {
    pub nonce: String,
    pub upstream: String,
    pub http: reqwest::Client,
    pub session: Arc<Session>,
    pub perms: Arc<Perms>,
    pub policy: Policy,
    pub workspace: PathBuf,
    pub scratch_root: PathBuf,
    pub cancel: watch::Receiver<bool>,
    pub pause: watch::Sender<bool>,
    pub asking: Arc<AtomicUsize>,
    pub interactive: bool,
    pub advertised: Mutex<HashMap<String, pkt::AdvertisedRefs>>,
}

struct PauseGuard<'a>(&'a ProxyCtx);

impl<'a> PauseGuard<'a> {
    fn enter(ctx: &'a ProxyCtx) -> Self {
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

async fn accept_loop(listener: TcpListener, ctx: Arc<ProxyCtx>) {
    loop {
        let Ok((stream, _)) = listener.accept().await else { break };
        let ctx = ctx.clone();
        tokio::spawn(async move {
            handle_conn(stream, ctx).await;
        });
    }
}

async fn handle_conn(mut stream: TcpStream, ctx: Arc<ProxyCtx>) {
    let req = match http1::read_request(&mut stream).await {
        Ok(r) => r,
        Err(e) => {
            http1::write_text_error(&mut stream, 400, &format!("construct git proxy: {e}")).await;
            return;
        }
    };
    let Some((repo, endpoint, upstream_suffix)) = parse_route(&ctx.nonce, &req.method, &req.target) else {
        http1::write_text_error(&mut stream, 403, "construct git proxy: unsupported Git Smart-HTTP endpoint").await;
        return;
    };
    if !ctx.session.is_repo_allowed(&repo) {
        let allowed = ctx.session.allowed_repos().join(", ");
        http1::write_text_error(
            &mut stream,
            403,
            &format!("construct git proxy: repository {repo:?} is not in [github] repos allowlist ({allowed})"),
        )
        .await;
        return;
    }

    match endpoint {
        Endpoint::InfoReceive => {
            if ctx.session.mode() == GithubMode::ReadOnly {
                http1::write_text_error(
                    &mut stream,
                    403,
                    "construct git proxy: write operations are disabled ([github] mode = \"read-only\")",
                )
                .await;
                return;
            }
            forward(&mut stream, &ctx, &repo, &req, &upstream_suffix, true, true).await;
        }
        Endpoint::Receive => {
            if ctx.session.mode() == GithubMode::ReadOnly {
                http1::write_text_error(
                    &mut stream,
                    403,
                    "construct git proxy: write operations are disabled ([github] mode = \"read-only\")",
                )
                .await;
                return;
            }
            if req.header("content-encoding").is_some() {
                http1::write_text_error(
                    &mut stream,
                    400,
                    "construct git proxy: compressed git-receive-pack bodies are not permitted",
                )
                .await;
                return;
            }
            let updates = match pkt::parse_receive_pack(&req.body) {
                Ok(u) => u,
                Err(e) => {
                    http1::write_text_error(&mut stream, 400, &format!("construct git proxy: {e}")).await;
                    return;
                }
            };
            let advertised =
                ctx.advertised.lock().unwrap_or_else(|e| e.into_inner()).get(&repo.to_ascii_lowercase()).cloned();
            let class = pkt::classify_push(&repo, &updates, advertised.as_ref(), &ctx.workspace, &ctx.scratch_root);
            if !approve_push(&ctx, &repo, &class).await {
                http1::write_text_error(
                    &mut stream,
                    403,
                    &format!("construct git proxy: git push to {} was not approved", class.scope),
                )
                .await;
                return;
            }
            forward(&mut stream, &ctx, &repo, &req, &upstream_suffix, true, false).await;
        }
        Endpoint::InfoUpload | Endpoint::Upload => {
            forward(&mut stream, &ctx, &repo, &req, &upstream_suffix, false, false).await;
        }
    }
}

async fn approve_push(ctx: &ProxyCtx, repo: &str, class: &pkt::PushClass) -> bool {
    let dangerous = class.dangerous.is_some();
    let grant_key = (!dangerous).then(|| format!("push:{}", repo.to_ascii_lowercase()));
    if !ctx.interactive {
        return !dangerous
            && grant_key.as_deref().is_some_and(|k| ctx.perms.has_scoped_operation_grant(k, "git:push", &class.scope));
    }
    let mut lines = vec![format!("Repository: {repo}")];
    if let Some(reason) = class.dangerous {
        lines.push(format!("Risk: {reason}"));
    }
    for item in &class.summary {
        lines.push(format!("  {item}"));
    }
    let ask = OperationAsk {
        operation: "git:push".into(),
        scope: class.scope.clone(),
        detail: lines.join("\n"),
        headline: Some(if dangerous {
            "Dangerous git push (requires approval every time):".into()
        } else {
            "Git push through the host proxy (token stays outside the sandbox):".into()
        }),
        grant_key,
        persist: !dangerous,
        once_only: dangerous,
        ..Default::default()
    };
    let _pause = PauseGuard::enter(ctx);
    ctx.perms.operation(ask, ctx.cancel.clone()).await
}

fn random_nonce() -> String {
    let seed =
        format!("{}-{}-{}", std::process::id(), crate::clock::now_nanos(), NEXT_NONCE.fetch_add(1, Ordering::Relaxed));
    let digest = Sha256::digest(seed.as_bytes());
    digest.iter().take(16).map(|b| format!("{b:02x}")).collect()
}
