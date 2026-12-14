//! Wiring `[github]` mode into a shell command's sandbox policy and
//! environment: starts a per-call host `gh` broker in `broker` / `read-only`
//! mode, or injects `GH_TOKEN` + isolated `GH_CONFIG_DIR` in `direct` mode (#496).

use crate::config::GithubMode;
use crate::github::{self, CallBroker, GitProxy};
use crate::sandbox::Policy;
use crate::tools::{Ctx, ToolError};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use tokio::sync::watch;

/// Per-call sandbox adjustments and broker handles kept alive until the command exits.
pub(super) struct Prepared {
    pub policy: Policy,
    pub env: Vec<(String, String)>,
    pub _broker: Option<CallBroker>,
    pub _git: Option<GitProxy>,
    pub pause: watch::Receiver<bool>,
}

pub(super) fn prepare(
    ctx: &Ctx,
    policy: &Policy,
    cwd: &Path,
    cancel: watch::Receiver<bool>,
    interactive: bool,
) -> Result<Prepared, ToolError> {
    let session = ctx.github();
    let (pause_tx, pause_rx) = watch::channel(false);
    match session.mode() {
        GithubMode::Off => {
            Ok(Prepared { policy: policy.clone(), env: Vec::new(), _broker: None, _git: None, pause: pause_rx })
        }
        GithubMode::Direct => {
            if policy.no_network {
                return Ok(Prepared {
                    policy: policy.clone(),
                    env: Vec::new(),
                    _broker: None,
                    _git: None,
                    pause: pause_rx,
                });
            }
            let direct = github::prepare_direct(&session, policy);
            let mut env = vec![("GH_CONFIG_DIR".into(), direct.config_dir.display().to_string())];
            if let Some(tok) = direct.token {
                env.push(("GH_TOKEN".into(), tok));
                env.extend(github::direct_git_env());
            }
            Ok(Prepared { policy: policy.clone(), env, _broker: None, _git: None, pause: pause_rx })
        }
        GithubMode::Broker | GithubMode::ReadOnly => {
            let asking = Arc::new(AtomicUsize::new(0));
            let perms = ctx.perms_handle();
            let scratch = ctx.host_scratch();
            let broker = CallBroker::start(
                session.clone(),
                perms.clone(),
                policy,
                scratch.clone(),
                cancel.clone(),
                pause_tx.clone(),
                asking.clone(),
                interactive,
            )
            .map_err(|e| ToolError::new("github_broker", e))?;
            let git = GitProxy::start(
                session,
                perms,
                policy,
                cwd.to_path_buf(),
                scratch,
                cancel,
                pause_tx,
                asking,
                interactive,
            )
            .map_err(|e| ToolError::new("github_broker", e))?;
            let mut run_policy = policy.clone();
            let mut env = Vec::new();
            if let Some(b) = &broker {
                let target = b.shim_target().to_path_buf();
                if !run_policy.system.contains(&target) {
                    run_policy.system.push(target);
                }
                env.push(("PATH".into(), prepend_path(b.shims_dir())));
                env.push((github::BROKER_ENV.into(), b.socket_path().display().to_string()));
            }
            if let Some(g) = &git {
                env.extend(g.env_vars());
            }
            Ok(Prepared { policy: run_policy, env, _broker: broker, _git: git, pause: pause_rx })
        }
    }
}

fn prepend_path(dir: &Path) -> String {
    let mut paths = vec![dir.to_path_buf()];
    if let Some(existing) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&existing));
    }
    std::env::join_paths(paths).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|_| dir.display().to_string())
}

/// Countdown timer that pauses while a mid-command broker permission ask is open.
pub(super) struct PauseableTimer {
    pause: watch::Receiver<bool>,
    watch_open: bool,
    paused: bool,
    remaining: std::time::Duration,
    tick_start: std::time::Instant,
    deadline: std::pin::Pin<Box<tokio::time::Sleep>>,
}

impl PauseableTimer {
    pub(super) fn new(timeout: std::time::Duration, pause: watch::Receiver<bool>) -> Self {
        let paused = *pause.borrow();
        Self {
            pause,
            watch_open: true,
            paused,
            remaining: timeout,
            tick_start: std::time::Instant::now(),
            deadline: Box::pin(tokio::time::sleep(timeout)),
        }
    }

    /// Wait until the non-paused countdown reaches zero.
    pub(super) async fn wait(&mut self) {
        loop {
            tokio::select! {
                _ = self.deadline.as_mut(), if !self.paused => return,
                res = self.pause.changed(), if self.watch_open => {
                    if res.is_err() {
                        self.watch_open = false;
                        continue;
                    }
                    let now_paused = *self.pause.borrow();
                    if now_paused && !self.paused {
                        self.remaining = self.remaining.saturating_sub(self.tick_start.elapsed());
                    } else if !now_paused && self.paused {
                        self.tick_start = std::time::Instant::now();
                        self.deadline.as_mut().reset(tokio::time::Instant::now() + self.remaining);
                    }
                    self.paused = now_paused;
                }
            }
        }
    }
}
