//! Wiring host-side brokers (`[github]` and `sudo`) into a shell command's
//! sandbox policy and environment: starts a per-call host `sudo` broker on
//! every shell call (#519, ADR 0091), plus a host `gh` broker in `broker` /
//! `read-only` mode or `GH_TOKEN` + isolated `GH_CONFIG_DIR` in `direct` mode
//! (#496, ADR 0086).

use crate::config::GithubMode;
use crate::github::{self, CallBroker, GitProxy};
use crate::sandbox::Policy;
use crate::sudo::{self, CallBroker as SudoBroker};
use crate::tools::{Ctx, ToolError};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use tokio::sync::watch;

/// Per-call sandbox adjustments and broker handles kept alive until the command exits.
pub(super) struct Prepared {
    pub policy: Policy,
    pub env: Vec<(String, String)>,
    pub _broker: Option<CallBroker>,
    pub _git: Option<GitProxy>,
    pub _sudo: Option<SudoBroker>,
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
    let perms = ctx.perms_handle();
    let (pause_tx, pause_rx) = watch::channel(false);
    let asking = Arc::new(AtomicUsize::new(0));

    let sudo_broker =
        SudoBroker::start(perms.clone(), policy, cancel.clone(), pause_tx.clone(), asking.clone(), interactive)
            .map_err(|e| ToolError::new("sudo_broker", e))?;

    let mut run_policy = policy.clone();
    let mut env = Vec::new();
    let mut shim_dirs: Vec<PathBuf> = Vec::new();
    let mut gh_broker = None;
    let mut git_proxy = None;

    if let Some(sb) = &sudo_broker {
        let target = sb.shim_target().to_path_buf();
        if !run_policy.system.contains(&target) {
            run_policy.system.push(target);
        }
        shim_dirs.push(sb.shims_dir().to_path_buf());
        env.push((sudo::BROKER_ENV.into(), sb.socket_path().display().to_string()));
    }

    match session.mode() {
        GithubMode::Off => {}
        GithubMode::Direct => {
            if !policy.no_network {
                let direct = github::prepare_direct(&session, policy);
                env.push(("GH_CONFIG_DIR".into(), direct.config_dir.display().to_string()));
                if let Some(tok) = direct.token {
                    env.push(("GH_TOKEN".into(), tok));
                    env.extend(github::direct_git_env());
                }
            }
        }
        GithubMode::Broker | GithubMode::ReadOnly => {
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
            if let Some(b) = &broker {
                let target = b.shim_target().to_path_buf();
                if !run_policy.system.contains(&target) {
                    run_policy.system.push(target);
                }
                shim_dirs.push(b.shims_dir().to_path_buf());
                env.push((github::BROKER_ENV.into(), b.socket_path().display().to_string()));
            }
            if let Some(g) = &git {
                env.extend(g.env_vars());
            }
            gh_broker = broker;
            git_proxy = git;
        }
    }

    if !shim_dirs.is_empty() {
        env.push(("PATH".into(), prepend_paths(&shim_dirs)));
    }

    Ok(Prepared { policy: run_policy, env, _broker: gh_broker, _git: git_proxy, _sudo: sudo_broker, pause: pause_rx })
}

fn prepend_paths(dirs: &[PathBuf]) -> String {
    let mut paths = dirs.to_vec();
    if let Some(existing) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&existing));
    }
    std::env::join_paths(paths)
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|_| dirs.iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join(":"))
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
