//! What the running hub's tasks share (#360, #361, #362): the registry, live
//! links by peer id, the pairing window, each peer's ACP session, and the
//! model proxy with what each peer's calls used, the model each asked for
//! and each peer's budget meter (#371, #390, #418), behind one mutex.
//!
//! The design choice: a link's task owns its socket, and everyone else
//! reaches it only through `Conn::tx` with a `ToLink`, so the control socket
//! and the peer tasks never contend for a stream. Every ACP line the hub
//! sends goes the same way, so lines leave in the order they were made.

use crate::budget::Meters;
use crate::files::Files;
use crate::held::Held;
use crate::proxy::{LlmUsage, Upstream};
use crate::registry::{Peer, Registry, State};
use crate::remote::Remote;
use crate::status::{PeerStatus, PeerSudo, Status};
use construct_core::config::Llm;
use construct_core::hub_state::{Connectivity, HubView};
use construct_core::permission::SudoAsk;
use construct_peer::PublicKey;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc, watch};

mod view;

/// Everything the hub's tasks share, behind one mutex.
pub(crate) struct Shared {
    pub(crate) files: Files,
    pub(crate) key: String,
    pub(crate) listen: Option<String>,
    pub(crate) readiness: crate::status::Readiness,
    pub(crate) registry: Registry,
    /// Live links by peer id (pinned, or waiting for a human).
    pub(crate) online: HashMap<String, Conn>,
    pub(crate) next_conn: u64,
    pub(crate) pairing_until: Option<u64>,
    /// Each pinned peer's ACP session, made on first use from its row.
    pub(crate) remotes: HashMap<String, Remote>,
    /// Where proxied model calls go (`proxy.rs`).
    pub(crate) upstream: Arc<Upstream>,
    /// What each peer's proxied calls used since the hub started.
    pub(crate) usage: HashMap<String, LlmUsage>,
    /// The model selector each peer last sent, override or not (#390).
    pub(crate) asked: HashMap<String, String>,
    /// Where each peer's model calls go (`local` or `hub`), from `Hello` (#514).
    pub(crate) llm_mode: HashMap<String, Llm>,
    /// Each peer's calls against its `[hub.budget]` (#418).
    pub(crate) meters: Meters,
    /// Webhooks held for offline peers (#420).
    pub(crate) held: Held,
    /// Where webhooks are accepted, when the hub accepts any (#420).
    pub(crate) webhooks: Option<String>,
    /// Last second each peer's confirmed activity was saved (#529).
    pub(crate) activity_saved: HashMap<String, u64>,
    /// The last classified hub view, including the last transition (#529).
    pub(crate) view: HubView,
    /// Peer-side `sudo` prompts waiting for a human, metadata only (#519).
    pub(crate) secrets: HashMap<String, PendingSecret>,
}

/// A pending peer-side `sudo` prompt. The password never lives here.
pub(crate) struct PendingSecret {
    pub(crate) conn: u64,
    pub(crate) request: u64,
    pub(crate) ask: SudoAsk,
}

/// One live link.
pub(crate) struct Conn {
    pub(crate) id: u64,
    pub(crate) remote: String,
    /// Tells the link's task what a human decided, or what to send.
    pub(crate) tx: mpsc::UnboundedSender<ToLink>,
    /// Set while the join waits for approval.
    pub(crate) waiting: Option<Waiting>,
}

/// A join held for a human.
pub(crate) struct Waiting {
    pub(crate) key: PublicKey,
    pub(crate) code: String,
    /// Unix seconds when the link turns the join away (`APPROVAL_TTL_SECS`).
    pub(crate) until: u64,
}

/// What a link's task is told to do: carry out a decision made over the
/// control socket, or send a line to the peer's agent.
#[derive(Debug)]
pub(crate) enum ToLink {
    Approved,
    Denied(String),
    Revoked(String),
    Acp(String),
    /// A webhook to relay on the `wake` channel (#420).
    Wake(construct_peer::wake::Relayed),
    /// A wake script request for the `script` channel, and where its
    /// answer goes (#421).
    Script(construct_peer::script::Op, tokio::sync::oneshot::Sender<construct_peer::script::Reply>),
    /// A one-shot secret answer for the `secret` channel (#519).
    Secret(construct_peer::secret::Msg),
}

/// What became of a webhook handed to [`Shared::relay`].
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Relay {
    Sent,
    Held,
    /// The peer is not online and pinned, and the route does not hold.
    Offline,
    /// Held webhooks for the peer are at `held::HELD_MAX`.
    Full,
}

pub(crate) type Hub = Arc<Mutex<Shared>>;

#[expect(
    clippy::unwrap_used,
    reason = "poisoned lock: a peer task panicked mid-update; the hub cannot trust its state"
)]
pub(crate) fn lock(hub: &Hub) -> MutexGuard<'_, Shared> {
    hub.lock().unwrap()
}

/// Resolves once the stop flag is set (and drops the non-`Send` borrow
/// `wait_for` returns before any later await).
pub(crate) async fn stopped(rx: &mut watch::Receiver<bool>) {
    let _ = rx.wait_for(|&s| s).await;
}

pub(crate) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Request ids a new `Remote` starts after: the clock in ms, so a restarted
/// hub never reuses an id an earlier one sent the same peer.
fn first_id() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

impl Shared {
    pub(crate) fn status(&self) -> Status {
        let row =
            |p: &Peer| {
                let conn = self.online.get(&p.id);
                let waiting = conn.and_then(|c| c.waiting.as_ref());
                let mut peer = p.clone();
                if let Some(w) = waiting {
                    peer.state = State::Pending;
                    peer.key = Some(w.key.to_hex());
                }
                let remote = self.remotes.get(&p.id);
                let connectivity = if conn.is_some() {
                    Connectivity::Connected
                } else if p.disconnected_at.is_some() {
                    Connectivity::Disconnected
                } else {
                    Connectivity::Unknown
                };
                PeerStatus {
                    peer: peer.clone(),
                    online: conn.is_some(),
                    remote: conn.map(|c| c.remote.clone()),
                    connectivity: Some(connectivity),
                    last_confirmed: Registry::last_confirmed(&peer),
                    code: waiting.map(|w| w.code.clone()),
                    llm: self.usage.get(&p.id).cloned(),
                    llm_mode: self.llm_mode.get(&p.id).copied().or_else(|| {
                        (self.asked.contains_key(&p.id) || self.usage.contains_key(&p.id)).then_some(Llm::Hub)
                    }),
                    asked_model: self.asked.get(&p.id).cloned(),
                    expires: waiting.map(|w| w.until),
                    working: remote.is_some_and(Remote::working),
                    questions: remote.map(Remote::questions).unwrap_or_default(),
                    sudo: self.secrets.get(&p.id).map(|s| PeerSudo { request: s.request, ask: s.ask.clone() }),
                    lanes: remote.map(Remote::lanes).unwrap_or_default(),
                    budget: self.meters.view(&p.id, self.upstream.cfg().hub.budget_for(&p.id), now()),
                    held: self.held.len(&p.id, now()),
                    version: remote.and_then(Remote::version).map(str::to_string),
                    activity: remote.filter(|r| r.working()).and_then(Remote::activity),
                }
            };
        let mut peers: Vec<PeerStatus> = self.registry.peers().iter().map(row).collect();
        // Joins inside a pairing window have no row until approved.
        let mut strays: Vec<PeerStatus> = self
            .online
            .iter()
            .filter(|(id, c)| c.waiting.is_some() && self.registry.get(id).is_none())
            .map(|(id, _)| row(&Peer::new(id, State::Pending)))
            .collect();
        strays.sort_by(|a, b| a.peer.id.cmp(&b.peer.id));
        peers.extend(strays);
        Status {
            running: true,
            pid: Some(std::process::id()),
            version: Some(env!("CARGO_PKG_VERSION").into()),
            listen: self.listen.clone(),
            readiness: Some(self.readiness.clone()),
            hub: self.current_view(now()),
            key: Some(self.key.clone()),
            socket: self.files.socket().display().to_string(),
            pairing_until: self.pairing_until.filter(|&u| u > now()),
            webhooks: self.webhooks.clone(),
            peers,
        }
    }

    /// Step pinned peer `id`'s session with `f`, keep its persistent part in
    /// the registry (saved when it changed), and send the lines `f` made down
    /// the live link, if there is one.
    pub(crate) fn drive(
        &mut self,
        id: &str,
        f: impl FnOnce(&mut Remote) -> Result<Vec<String>, String>,
    ) -> Result<(), String> {
        let Some(row) = self.registry.get_mut(id).filter(|p| p.state == State::Pinned) else {
            return Err(format!("no pinned peer {id}"));
        };
        let remote = self.remotes.entry(id.to_string()).or_insert_with(|| Remote::new(Some(row), first_id()));
        let lines = f(remote)?;
        let changed = remote.sync(row);
        if let Some(conn) = self.online.get(id) {
            for line in lines {
                let _ = conn.tx.send(ToLink::Acp(line));
            }
        }
        if changed {
            self.save();
        }
        Ok(())
    }

    /// Send webhook `w` to pinned peer `peer`'s live link, or hold it until
    /// `hold` (unix seconds) when the route holds for an offline peer that
    /// the registry knows (expected or pinned).
    pub(crate) fn relay(&mut self, peer: &str, w: construct_peer::wake::Relayed, hold: Option<u64>) -> Relay {
        let live = self.pinned(peer) && self.online.get(peer).is_some_and(|c| c.waiting.is_none());
        if let Some(conn) = self.online.get(peer).filter(|_| live) {
            // A link that ended since the check takes it with it: as offline.
            return if conn.tx.send(ToLink::Wake(w)).is_ok() { Relay::Sent } else { Relay::Offline };
        }
        // Held only for a peer the registry knows and has not revoked.
        let known = self.registry.get(peer).is_some_and(|p| p.state != State::Revoked);
        match hold.filter(|_| known) {
            Some(until) if self.held.push(peer, w, until, now()) => Relay::Held,
            Some(_) => Relay::Full,
            None => Relay::Offline,
        }
    }

    /// Hand the webhooks held for `peer` to its link, now attached.
    pub(crate) fn flush_held(&mut self, peer: &str) {
        let held = self.held.take(peer, now());
        if let Some(conn) = self.online.get(peer) {
            for w in held {
                let _ = conn.tx.send(ToLink::Wake(w));
            }
        }
    }

    /// Whether `id` may make model calls: only while its key is pinned.
    pub(crate) fn pinned(&self, id: &str) -> bool {
        self.registry.get(id).is_some_and(|p| p.state == State::Pinned)
    }

    /// Record confirmed authenticated activity from `id`, saving at most once
    /// a second so an abrupt hub exit still has an honest last-confirmed time
    /// without writing the registry on every streamed delta (#529).
    pub(crate) fn activity(&mut self, id: &str, now: u64) {
        self.registry.activity(id, now);
        let saved = self.activity_saved.get(id).copied().unwrap_or(0);
        if now.saturating_sub(saved) >= 1 || saved == 0 {
            self.activity_saved.insert(id.to_string(), now);
            self.save();
        }
    }

    pub(crate) fn save(&self) {
        if let Err(e) = self.registry.save(&self.files.registry()) {
            eprintln!("construct hub: saving the peer registry failed: {e:#}");
        }
    }
}
