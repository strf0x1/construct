//! `construct peer` behind the `peer` feature (#361, #362): join a hub, then
//! run this machine's agent for it. The peer's key lives in
//! `$CONSTRUCT_HOME/peer.key` (`0600`, created on first run, reused after); a
//! join token comes from `--join` or `CONSTRUCT_JOIN` and rides inside the
//! encrypted channel. The wire logic is `construct_peer::join`; the agent is
//! `construct acp`'s server (`acp::server::serve`) on the link's `acp`
//! channel. A stamped binary (#363) supplies `--url`, `--hub-key`, `--id`
//! and `--cwd` when they are not given, and runs this with no arguments. With
//! `llm = "hub"` (#371) the agent's model calls go to a loopback gateway
//! (`construct_peer::gateway`) that relays them to the hub, so the peer
//! holds no API key. `scripts.rs` answers the hub's wake script pushes (#421).
//!
//! The design choice: once joined, a lost link is a detach, not an exit. The
//! agent keeps its sessions, running turns and unanswered questions while the
//! peer redials with backoff, and the hub reattaches with `session/load`
//! (ADR 0071). Only a revocation, a refusal, or SIGTERM/SIGINT stops it, and
//! only then are turns cancelled. A peer the hub held for approval redials
//! the same way (#388): the new link is a new handshake, so it waits again
//! under a new code, and admission decides afresh (a closed pairing window
//! refuses it).
//!
//! Staying up (#367, #389, ADR 0076, 0077): `--install` writes a systemd
//! unit or a launchd job that runs this with `--require-key` and restarts it
//! after any exit but `service::EXIT_NO_RESTART`, the code for an end
//! restarting cannot fix: revoked, refused, denied, or no key to rejoin
//! with. That exit also leaves `service::STOPPED`, which launchd reads.

use anyhow::{Context, Result, bail};
use construct_core::acp::server;
use construct_core::config::{Config, Llm, LlmGateway, Paths, stamp};
use construct_core::tools::ToolSources;
use construct_core::wake::{RelaySource, WakeSources};
use construct_peer::gateway::{self, Relay};
use construct_peer::join::{Outbox, Outcome};
use construct_peer::{Hello, PublicKey, keyfile, service};
use install::{Target, install, uninstall};
use scripts::Answers;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::mpsc;

mod follow;
mod install;
mod scripts;
mod secret;

#[derive(clap::Args, Default)]
pub(super) struct PeerArgs {
    /// The hub's URL (`ws://host:port` or `wss://…`; default: the stamped one).
    #[arg(long)]
    url: Option<String>,
    /// The hub's public key (`construct hub key` prints it; default: the
    /// stamped one).
    #[arg(long)]
    hub_key: Option<String>,
    /// This peer's id at the hub (default: the stamped one).
    #[arg(long)]
    id: Option<String>,
    /// A join token from `construct hub invite` (or `CONSTRUCT_JOIN`).
    #[arg(long)]
    join: Option<String>,
    /// The directory the agent works in (default: the stamped one, else
    /// where this was started).
    #[arg(long)]
    cwd: Option<PathBuf>,
    /// Keep this joined peer running: copy the binary out of its workspace
    /// and write a systemd unit (Linux) or a launchd job (macOS) that starts
    /// it at boot or login and restarts it after a crash.
    #[arg(long, conflicts_with_all = ["uninstall", "join"])]
    install: bool,
    /// Stop and remove the unit `--install` wrote.
    #[arg(long)]
    uninstall: bool,
    /// With --install or --uninstall: a system service (a systemd system unit
    /// or a LaunchDaemon; starts at boot, binary in /usr/local/bin) instead
    /// of a user one.
    #[arg(long)]
    system: bool,
    /// With --install --system: run the service as this account instead of
    /// root, and hand it the peer's home (its own ~/.construct unless
    /// CONSTRUCT_HOME names one).
    #[arg(long, value_name = "NAME", requires_all = ["install", "system"])]
    user: Option<String>,
    /// With --install: copy this environment variable into a 0600 file the
    /// unit reads (API keys for `llm = "local"`); repeatable.
    #[arg(long = "env", value_name = "NAME", requires = "install")]
    env: Vec<String>,
    /// Never create a key: without `peer.key` this peer needs a new join and
    /// exits with the code that stops a restart. The installed unit runs so.
    #[arg(long)]
    require_key: bool,
}

/// End the peer for good: print why, leave `service::STOPPED` (launchd's
/// signal), and exit with the code that tells a systemd unit not to restart
/// it.
fn gone(home: &std::path::Path, why: &str) -> ! {
    eprintln!("construct: {why}");
    if let Err(e) = service::mark_stopped(home, why) {
        eprintln!("construct: could not write {}: {e}", home.join(service::STOPPED).display());
    }
    std::process::exit(service::EXIT_NO_RESTART)
}

/// A flag, else the stamped value, else an error naming the flag.
fn flag_or_stamp(flag: Option<String>, stamped: Option<&String>, name: &str) -> Result<String> {
    flag.or_else(|| stamped.cloned()).with_context(|| format!("--{name} is required (this binary is not stamped)"))
}

pub(super) async fn run(
    mut cfg: Config,
    paths: Paths,
    sources: ToolSources,
    wake_sources: WakeSources,
    scripts: super::Scripts,
    args: PeerArgs,
) -> Result<()> {
    let stamped = stamp::current()?.map(|s| &s.peer);
    let id = flag_or_stamp(args.id.clone(), stamped.map(|p| &p.id), "id")?;
    if args.uninstall {
        return uninstall(&id, args.system);
    }
    let url = flag_or_stamp(args.url.clone(), stamped.map(|p| &p.url), "url")?;
    let hub_key = flag_or_stamp(args.hub_key.clone(), stamped.map(|p| &p.hub_key), "hub-key")?;
    let hub = PublicKey::from_hex(&hub_key).context("--hub-key is not a 64-character hex key")?;
    let path = paths.home.join("peer.key");
    let cwd = match args.cwd.clone().or_else(|| stamped.and_then(|p| p.cwd.as_ref()).map(PathBuf::from)) {
        Some(c) => c.canonicalize().with_context(|| format!("--cwd {}", c.display()))?,
        None => std::env::current_dir()?,
    };
    if args.install {
        let target = Target { id: &id, url: &url, hub_key: &hub_key, cwd: &cwd };
        return install(&cfg, &paths, &target, &args);
    }
    scripts.attach_tools(&cfg, &cwd);
    scripts.attach_project(&paths, &cwd);
    let key = if args.require_key {
        match keyfile::load(&path).context("peer key")? {
            Some(k) => k,
            None => gone(
                &paths.home,
                &format!(
                    "no peer key at {}: {id} needs a new join (at the hub: `construct hub revoke {id}` if it is \
                 still pinned, then `construct hub invite {id}`)",
                    path.display()
                ),
            ),
        }
    } else {
        keyfile::load_or_create(&path).context("peer key")?
    };
    let token = args.join.or_else(|| std::env::var("CONSTRUCT_JOIN").ok()).filter(|t| !t.is_empty());
    let mut hello = Hello::new(&id).with_cwd(cwd.display().to_string()).with_llm(cfg.llm);
    if let Some(t) = token {
        hello = hello.with_join_token(t);
    }

    let (llm_out, llm) = mpsc::unbounded_channel();
    let relay = Relay::new(llm_out);
    if cfg.llm == Llm::Hub {
        let gw = gateway::start(relay.clone()).await.context("start the model gateway")?;
        cfg.llm_gateway = Some(LlmGateway { base_url: gw.base_url, token: gw.token });
        eprintln!("peer: model calls go through the hub (llm = \"hub\")");
    }
    // Webhooks the hub relays (#420) feed `kind = "webhook"` triggers.
    let (hooks, relayed) = RelaySource::channel();
    let wake_sources = wake_sources.with_source(relayed);
    let (to_agent, input) = mpsc::unbounded_channel();
    let (out, acp) = mpsc::unbounded_channel();
    let (secret_out, secret) = mpsc::unbounded_channel();
    let secret_bridge = Arc::new(secret::Bridge::new(secret_out));
    let home = paths.home.clone();
    let agent = tokio::spawn(server::serve_with_wakes(
        cfg,
        paths,
        sources,
        wake_sources,
        cwd,
        Some(id.clone()),
        Some(secret_bridge.clone()),
        input,
        out,
    ));
    let (answers, script) = Answers::new(scripts);
    let mut outbox = Outbox { acp, llm, script, secret };
    // An installed peer was joined before, so a hub it cannot reach yet
    // (booting, the network not up) is retried, not an exit.
    let links = follow::run(
        &url,
        &key,
        hub,
        &mut hello,
        &id,
        args.require_key,
        &to_agent,
        &relay,
        &hooks,
        &answers,
        &secret_bridge,
        &mut outbox,
    );
    let outcome = tokio::select! {
        o = links => Some(o),
        () = stop_signal() => None,
        () = lifeline_death() => None,
    };
    // Closing the agent's input cancels its turns and lets them drain.
    drop(to_agent);
    let _ = agent.await;
    let outcome = match outcome {
        None => {
            eprintln!("peer: stopping");
            return Ok(());
        }
        Some(o) => o.with_context(|| format!("joining the hub at {url}"))?,
    };
    match outcome {
        Outcome::Closed(reason) => {
            eprintln!("peer: the hub closed the link{}", reason.map(|r| format!(": {r}")).unwrap_or_default());
            Ok(())
        }
        Outcome::Lost(why) => bail!("lost the hub: {why}"),
        Outcome::Refused(why) => gone(&home, &format!("the hub refused {id}: {why}")),
        Outcome::Denied(why) => gone(&home, &format!("the hub denied {id}: {why}")),
        Outcome::Revoked(reason) => {
            keyfile::delete(&path).with_context(|| format!("delete {}", path.display()))?;
            let why = reason.map(|r| format!(" ({r})")).unwrap_or_default();
            gone(&home, &format!("the hub revoked {id}{why}; deleted {}", path.display()))
        }
    }
}

/// The spawner's death, if this peer was spawned with a lifeline (#449):
/// EOF on the lifeline fd stops the peer like a signal. A peer started by
/// hand or by a service manager has no lifeline and this never fires, so
/// ADR 0076's stay-up behaviour is unchanged.
async fn lifeline_death() {
    #[cfg(unix)]
    {
        // `wait_for_death` returns false at once when there is no lifeline;
        // only an EOF (true) may stop the peer.
        if construct_core::lifeline::wait_for_death().await {
            return;
        }
    }
    std::future::pending::<()>().await;
}

/// SIGTERM or SIGINT: the explicit ways to stop a joined peer.
async fn stop_signal() {
    match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        Ok(mut term) => {
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
        }
        Err(_) => {
            let _ = tokio::signal::ctrl_c().await;
        }
    }
}
