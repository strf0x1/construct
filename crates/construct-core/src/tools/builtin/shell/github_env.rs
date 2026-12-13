//! Wiring `[github]` mode into a shell command's sandbox policy and
//! environment: starts a per-call host `gh` broker in `broker` / `read-only`
//! mode, or injects `GH_TOKEN` + isolated `GH_CONFIG_DIR` in `direct` mode (#496).

use crate::config::GithubMode;
use crate::github::{self, CallBroker};
use crate::sandbox::Policy;
use crate::tools::{Ctx, ToolError};
use std::path::Path;
use tokio::sync::watch;

/// Per-call sandbox adjustments and broker handle kept alive until the command exits.
pub(super) struct Prepared {
    pub policy: Policy,
    pub env: Vec<(String, String)>,
    pub _broker: Option<CallBroker>,
    pub pause: watch::Receiver<bool>,
}

pub(super) fn prepare(
    ctx: &Ctx,
    policy: &Policy,
    cancel: watch::Receiver<bool>,
    interactive: bool,
) -> Result<Prepared, ToolError> {
    let session = ctx.github();
    let (pause_tx, pause_rx) = watch::channel(false);
    match session.mode() {
        GithubMode::Off => Ok(Prepared { policy: policy.clone(), env: Vec::new(), _broker: None, pause: pause_rx }),
        GithubMode::Direct => {
            if policy.no_network {
                return Ok(Prepared { policy: policy.clone(), env: Vec::new(), _broker: None, pause: pause_rx });
            }
            let direct = github::prepare_direct(&session, policy);
            let mut env = vec![("GH_CONFIG_DIR".into(), direct.config_dir.display().to_string())];
            if let Some(tok) = direct.token {
                env.push(("GH_TOKEN".into(), tok));
            }
            Ok(Prepared { policy: policy.clone(), env, _broker: None, pause: pause_rx })
        }
        GithubMode::Broker | GithubMode::ReadOnly => {
            let broker = CallBroker::start(
                session,
                ctx.perms_handle(),
                policy,
                ctx.host_scratch(),
                cancel,
                pause_tx,
                interactive,
            )
            .map_err(|e| ToolError::new("github_broker", e))?;
            let Some(broker) = broker else {
                return Ok(Prepared { policy: policy.clone(), env: Vec::new(), _broker: None, pause: pause_rx });
            };
            let mut run_policy = policy.clone();
            let target = broker.shim_target().to_path_buf();
            if !run_policy.system.contains(&target) {
                run_policy.system.push(target);
            }
            let env = vec![
                ("PATH".into(), prepend_path(broker.shims_dir())),
                (github::BROKER_ENV.into(), broker.socket_path().display().to_string()),
            ];
            Ok(Prepared { policy: run_policy, env, _broker: Some(broker), pause: pause_rx })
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
