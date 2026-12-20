//! The running hub: peer listener, control socket, shutdown (#360).
//!
//! Startup order is the design choice: take the instance lock first, so a
//! second hub fails before it touches the key, the socket or the port; then
//! load the key and registry. Foreground hubs bind the port before replacing
//! the socket file. Managed hubs expose local control while waiting for a
//! route. Each peer connection runs WebSocket upgrade, Noise IK and the
//! mandatory 1-RTT `Hello` under one deadline before the registry sees it, so
//! a scanner without the hub's public key never reaches a log line, a row, or
//! the status; what happens after is `conn.rs`, the shared state
//! `state.rs`, and the control socket's operations `ops.rs`. Shutdown (`construct hub stop`, SIGINT or SIGTERM) closes every
//! link with a `Close`, saves the registry and removes the socket; the lock
//! goes with the process.

mod listener;

use crate::control::{self, Request};
use crate::files::Files;
use crate::lock;
use crate::proxy::Upstream;
use crate::registry::Registry;
use crate::service::Installation;
use crate::state::{Hub, Shared, lock as hub_lock, stopped};
use crate::status::{Readiness, Route, Status};
use crate::webhook;
use anyhow::{Context, Result};
use construct_core::config::Config;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinSet;

/// The default peer listen address: loopback only. A Tailscale or LAN drop
/// (#364) passes the tailnet or LAN interface explicitly.
pub const DEFAULT_LISTEN: &str = "127.0.0.1:9443";
/// The port of [`DEFAULT_LISTEN`], also used for `--listen tailscale`.
pub use crate::tailnet::DEFAULT_PORT;

/// How long shutdown waits for peer links to say goodbye.
const CLOSE_GRACE: Duration = Duration::from_secs(2);

/// How to run a hub.
#[derive(Debug, Clone)]
pub struct Options {
    pub home: PathBuf,
    /// `host:port` to accept peer WebSocket connections on (`:0` picks a port).
    pub listen: String,
    /// The host's config: where `llm = "hub"` peers' model calls go, and
    /// with which key (#371).
    pub cfg: Config,
}

/// Run a hub until it is stopped. `ready` is called once everything is bound,
/// with the first status (so a caller can print the URL and key).
pub async fn serve(opts: Options, ready: impl FnOnce(&Status)) -> Result<()> {
    run(opts, None, ready).await
}

/// A managed job must reload the same identity. Network readiness is
/// independent of local control, including while the first bind is pending.
pub async fn serve_managed(files: Files, cfg: Config) -> Result<()> {
    let job = Installation::required(&files)?;
    crate::service::validate(&job.listen)?;
    let opts = Options { home: files.home, listen: job.listen.clone(), cfg };
    run(opts, Some(job), |_| {}).await
}

/// The spawner's death, if this hub was spawned with a lifeline (#449):
/// EOF on the lifeline fd shuts the hub down like a signal. A hub started
/// by hand or by a service manager has no lifeline and this never fires.
async fn lifeline_death() {
    #[cfg(unix)]
    {
        // `wait_for_death` returns false at once when there is no lifeline;
        // only an EOF (true) may end the hub.
        if construct_core::lifeline::wait_for_death().await {
            return;
        }
    }
    std::future::pending::<()>().await;
}

async fn run(opts: Options, job: Option<Installation>, ready: impl FnOnce(&Status)) -> Result<()> {
    let files = Files::new(&opts.home);
    let socket = files.checked_socket()?;
    let _instance = lock::acquire(&files.lock())?;
    let keypair = Arc::new(match &job {
        Some(job) => job.identity(&files)?,
        None => files.keypair()?,
    });
    let registry = Registry::load(&files.registry())?;
    let mut readiness = Readiness::starting(opts.listen.clone(), job.is_some(), crate::state::now());
    let (tcp, listen) = if job.is_some() {
        (None, None)
    } else {
        let tcp = TcpListener::bind(&opts.listen).await.with_context(|| format!("listen on {}", opts.listen))?;
        let url = format!("ws://{}", tcp.local_addr()?);
        readiness.listening(Route::Unknown, crate::state::now());
        (Some(tcp), Some(url))
    };
    // Webhooks (#420): bound and their secrets resolved before anything is
    // reported ready, so a bad address or a missing secret stops the start.
    let hooks = match &opts.cfg.hub.webhooks_listen {
        Some(addr) => Some((webhook::bind(addr).await?, webhook::Routes::resolve(&opts.cfg.hub)?)),
        None => None,
    };
    let webhooks = match &hooks {
        Some((tcp, _)) => Some(format!("http://{}/hooks/", tcp.local_addr()?)),
        None => None,
    };
    let ctl = control::bind(&socket)?;
    let upstream = Arc::new(Upstream::new(opts.cfg)?);

    let hub: Hub = Arc::new(Mutex::new(Shared {
        files,
        key: keypair.public().to_hex(),
        listen,
        readiness,
        registry,
        online: HashMap::new(),
        next_conn: 1,
        pairing_until: None,
        remotes: HashMap::new(),
        upstream,
        usage: HashMap::new(),
        meters: Default::default(),
        held: Default::default(),
        webhooks,
        asked: HashMap::new(),
        llm_mode: HashMap::new(),
        activity_saved: HashMap::new(),
        view: crate::status::HubView::default(),
        secrets: HashMap::new(),
    }));
    {
        let mut state = hub_lock(&hub);
        let now = crate::state::now();
        state.refresh_view(now);
    }
    let (stop_tx, stop_rx) = watch::channel(false);

    let ctl_hub = hub.clone();
    let ctl_stop = stop_tx.clone();
    let ctl_task = tokio::spawn(control::serve(ctl, move |req: Request| hub_lock(&ctl_hub).handle(req, &ctl_stop)));
    let hooks_task = hooks.map(|(tcp, routes)| tokio::spawn(webhook::serve(tcp, hub.clone(), routes, stop_rx.clone())));

    ready(&hub_lock(&hub).status());

    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut peers = JoinSet::new();
    let mut stopping = stop_rx.clone();
    tokio::select! {
        () = listener::run(&hub, &mut peers, keypair, stop_rx.clone(), tcp, &opts.listen) => {}
        () = stopped(&mut stopping) => {}
        () = lifeline_death() => {}
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }

    let _ = stop_tx.send(true);
    let _ = tokio::time::timeout(CLOSE_GRACE, async { while peers.join_next().await.is_some() {} }).await;
    peers.abort_all();
    ctl_task.abort();
    if let Some(t) = hooks_task {
        t.abort();
    }
    let shared = hub_lock(&hub);
    shared.save();
    let _ = std::fs::remove_file(&socket);
    if let Ok(offline) = Status::offline(&shared.files) {
        let mut view = offline.view();
        if view.last_transition.as_ref().map(|t| t.state) != Some(view.state) {
            view.last_transition = Some(construct_core::hub_state::Transition {
                state: view.state,
                at: crate::state::now(),
                reason: view.reason.clone(),
            });
        }
        crate::status::save_record(&shared.files, &view);
    }
    Ok(())
}
