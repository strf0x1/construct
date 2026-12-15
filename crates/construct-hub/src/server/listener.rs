//! Peer listener supervision (#528). Keep accepting during a provider
//! probe. Losing the listener never tears down the control socket, peer
//! sessions or the registry lock. Existing links have their own keepalive.

use super::DEFAULT_PORT;
use crate::conn;
use crate::state::{Hub, lock, now};
use crate::status::Route;
use crate::tailnet;
use anyhow::{Context, Result};
use construct_core::config::write_atomic;
use construct_peer::{Backoff, Keypair};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinSet;

const PROBE_INTERVAL: Duration = Duration::from_secs(5);

/// Direct listeners can be tunnel origins. Only a provider with a local
/// readiness signal needs polling after binding.
enum Target<'a> {
    Direct(&'a str),
    Tailnet(u16),
}

impl Target<'_> {
    async fn resolve(&self) -> Result<(String, Route)> {
        match self {
            Self::Direct(addr) => Ok((addr.to_string(), Route::Unknown)),
            Self::Tailnet(port) => {
                let node = tailnet::probe().await?;
                Ok((format!("{}:{port}", node.ip), Route::ProviderReady))
            }
        }
    }
}

async fn bind(addr: &str) -> Result<(TcpListener, String)> {
    let listener = tokio::time::timeout(Duration::from_secs(10), TcpListener::bind(addr))
        .await
        .context("listener address lookup timed out")?
        .with_context(|| format!("cannot bind {addr}; check the interface and port or change --listen"))?;
    let url = format!("ws://{}", listener.local_addr()?);
    Ok((listener, url))
}

pub(super) async fn run(
    hub: &Hub,
    peers: &mut JoinSet<()>,
    key: Arc<Keypair>,
    stop: watch::Receiver<bool>,
    mut tcp: Option<TcpListener>,
    spec: &str,
) {
    let managed = tcp.is_none();
    let target = match tailnet::listen_port(spec, DEFAULT_PORT) {
        Some(Ok(port)) => Target::Tailnet(port),
        _ => Target::Direct(spec),
    };
    let mut backoff = Backoff::new(Duration::from_secs(1), Duration::from_secs(30));
    let mut delay = Duration::ZERO;
    let address = lock(hub).files.home.join("hub/last-listener");
    let mut last = if managed { std::fs::read_to_string(&address).ok() } else { None };
    let mut current = None;
    loop {
        let wait = delay;
        let probe = async {
            tokio::time::sleep(wait).await;
            target.resolve().await
        };
        tokio::pin!(probe);
        // Resolving the provider cannot starve accepts. Conversely a stream
        // of incoming peers must not restart the probe timer.
        let result = if let Some(listener) = &tcp {
            let monitor = managed && matches!(target, Target::Tailnet(_));
            loop {
                tokio::select! {
                    result = &mut probe, if monitor => break result,
                    stream = listener.accept() => match stream {
                        Ok((stream, addr)) => {
                            peers.spawn(conn::run(hub.clone(), key.clone(), stream, addr, stop.clone()));
                            while peers.try_join_next().is_some() {}
                        }
                        Err(e) => {
                            eprintln!("construct hub: accept failed: {e}");
                            tokio::time::sleep(Duration::from_millis(250)).await;
                        }
                    }
                }
            }
        } else {
            probe.await
        };

        let (route, failure) = match result {
            Ok((addr, route)) => {
                if current.as_ref() == Some(&addr) {
                    continue;
                }
                if tcp.take().is_some() {
                    let mut state = lock(hub);
                    state.listen = None;
                    state.readiness.phase = crate::status::Phase::Starting;
                    state.readiness.since = Some(now());
                    let at = now();
                    state.refresh_view(at);
                }
                match bind(&addr).await {
                    Ok((listener, url)) => {
                        backoff.reset();
                        delay = PROBE_INTERVAL;
                        tcp = Some(listener);
                        current = Some(addr);
                        eprintln!("construct hub: peers dial {url}");
                        let changed = last.as_ref() != Some(&url);
                        if changed && let Err(e) = write_atomic(&address, url.as_bytes()) {
                            eprintln!("construct hub: cannot record listener: {e}");
                        }
                        let mut state = lock(hub);
                        if changed {
                            state.readiness.previous_listen = last.replace(url.clone());
                        }
                        state.listen = Some(url);
                        let at = now();
                        state.readiness.listening(route, at);
                        state.refresh_view(at);
                        continue;
                    }
                    Err(e) => (route, e),
                }
            }
            Err(e) => (Route::ProviderUnavailable, e),
        };
        tcp = None;
        current = None;
        delay = backoff.next_delay();
        let mut state = lock(hub);
        state.listen = None;
        let at = now();
        state.readiness.waiting(route, format!("{failure:#}"), at, at + delay.as_secs().max(1));
        state.refresh_view(at);
    }
}
