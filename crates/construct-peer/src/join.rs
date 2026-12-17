//! The peer's side of joining a hub (#361): dial, Noise IK + `Hello` (with
//! the join token, if any, inside the encrypted channel), then follow the
//! hub's verdict until the link ends. Once joined, the `acp` channel carries
//! the hub's ACP client to the peer's agent and back (#362).
//!
//! The design choice: the peer never decides trust. It reports what the hub
//! said as `Event`s (joined, waiting with the SAS code a human compares at
//! the hub, an ACP line) and ends with an `Outcome`; the caller prints them
//! and, on `Revoked`, deletes the key. There is nothing to type back on the
//! peer, and no ACP line crosses a link the hub has not accepted (ADR 0070).

use crate::envelope::{Channel, Control, Envelope, Hello, PINNED_MAX_ENVELOPE};
use crate::error::WireError;
use crate::keepalive::{KeepAlive, KeepAliveState, recv_with_keepalive};
use crate::keys::{Keypair, PublicKey};
use crate::llm::Frame;
use crate::noise::{DEFAULT_HANDSHAKE_TIMEOUT, handshake_initiator};
use crate::ws::connect_ws;
use tokio::sync::mpsc;

/// Something the hub said while the link is up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The hub holds the join for a human; the same code shows at the hub.
    Waiting { code: String },
    /// This key is pinned for the peer id; `secret` says the hub speaks the
    /// `secret` channel (#519).
    Joined { secret: bool },
    /// One ACP line from the hub, for the local agent (only once joined).
    Acp(String),
    /// A model response frame from the hub, for the gateway (only once joined).
    Llm(Frame),
    /// A webhook the hub verified, for the local wake bus (only once joined).
    Wake(crate::wake::Relayed),
    /// A request about this peer's wake scripts (only once joined, #421);
    /// its answer goes on `Outbox::script` with the same id.
    Script { id: u64, op: crate::script::Op },
    /// A `sudo` secret-prompt answer from the hub (only once joined, #519).
    Secret(crate::secret::Msg),
}

/// What the peer sends the hub once joined: its agent's ACP lines, the
/// gateway's model calls and its answers about wake scripts. Anything queued while no link was joined was for
/// an earlier link and is dropped when the next one joins.
pub struct Outbox {
    pub acp: mpsc::UnboundedReceiver<String>,
    pub llm: mpsc::UnboundedReceiver<Frame>,
    pub script: mpsc::UnboundedReceiver<crate::script::Msg>,
    pub secret: mpsc::UnboundedReceiver<crate::secret::Msg>,
}

/// How the link ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Turned away with no verdict before (wrong or expired token, unknown
    /// id, a known id with another key, too many waiting), with the hub's
    /// reason.
    Refused(String),
    /// A human denied the join at the hub.
    Denied(String),
    /// The hub revoked this key: delete it and stop.
    Revoked(Option<String>),
    /// The hub closed a link it had held or joined (shutting down, a newer
    /// link for this id), with its reason.
    Closed(Option<String>),
    /// The transport dropped.
    Lost(String),
}

/// Dial `url`, authenticate as `key` to the hub holding `hub`, send `hello`,
/// and follow the hub until the link ends. Once joined, each line on
/// `out.acp` goes to the hub on the `acp` channel and each frame on `out.llm`
/// on the `llm` channel; what was queued before then is dropped. A
/// handshake that fails (wrong hub key, a hub that is not there) is an `Err`;
/// a revoked key completes it and is told `Revoke` (#367).
pub async fn run(
    url: &str,
    key: &Keypair,
    hub: PublicKey,
    hello: &Hello,
    out: &mut Outbox,
    mut on: impl FnMut(Event),
) -> Result<Outcome, WireError> {
    let dial = async {
        let ws = connect_ws(url).await?;
        handshake_initiator(ws, key, hub, hello, PINNED_MAX_ENVELOPE).await
    };
    let mut link = tokio::time::timeout(DEFAULT_HANDSHAKE_TIMEOUT, dial)
        .await
        .map_err(|_| WireError::Protocol("the hub did not answer the handshake".into()))??;
    let mut joined = false;
    // The hub said `Pending`: its verdict on this link is given.
    let mut held = false;
    let mut ka = KeepAliveState::new();
    loop {
        let got = tokio::select! {
            got = recv_with_keepalive(&mut link, KeepAlive::default(), &mut ka) => got,
            Some(line) = out.acp.recv(), if joined => {
                if let Err(e) = link.send(&Envelope::new(Channel::Acp, line.into_bytes())).await {
                    return Ok(Outcome::Lost(e.to_string()));
                }
                continue;
            }
            Some(frame) = out.llm.recv(), if joined => {
                if let Err(e) = link.send(&frame.encode()?).await {
                    return Ok(Outcome::Lost(e.to_string()));
                }
                continue;
            }
            Some(reply) = out.script.recv(), if joined => {
                if let Err(e) = link.send(&reply.encode()?).await {
                    return Ok(Outcome::Lost(e.to_string()));
                }
                continue;
            }
            Some(msg) = out.secret.recv(), if joined => {
                if let Err(e) = link.send(&msg.encode()?).await {
                    return Ok(Outcome::Lost(e.to_string()));
                }
                continue;
            }
        };
        let env = match got {
            Ok(env) => env,
            // Before a verdict too: a hub that turns a peer away says so with
            // `Close`, so a dropped transport is only ever lost (#367).
            Err(e) => return Ok(Outcome::Lost(e.to_string())),
        };
        match env.channel {
            Channel::Control => {}
            Channel::Acp if joined => {
                on(Event::Acp(String::from_utf8_lossy(&env.bytes).into_owned()));
                continue;
            }
            Channel::Llm if joined => {
                on(Event::Llm(Frame::decode(&env)?));
                continue;
            }
            Channel::Wake if joined => {
                // One the peer cannot read is dropped, never fatal to the link.
                if let Ok(w) = crate::wake::Relayed::decode(&env) {
                    on(Event::Wake(w));
                }
                continue;
            }
            Channel::Script if joined => {
                // A reply from the hub, or garbage: nothing to answer.
                if let Ok(crate::script::Msg::Request { id, op }) = crate::script::Msg::decode(&env) {
                    on(Event::Script { id, op });
                }
                continue;
            }
            Channel::Secret if joined => {
                // A secret answer, or garbage: the caller matches the id.
                if let Ok(msg) = crate::secret::Msg::decode(&env) {
                    on(Event::Secret(msg));
                }
                continue;
            }
            // Nothing but control before the hub accepts.
            Channel::Acp | Channel::Llm | Channel::Wake | Channel::Script | Channel::Secret => continue,
        }
        match env.decode_control()? {
            Control::Pending => {
                held = true;
                on(Event::Waiting { code: link.handshake_hash().sas_code() });
            }
            Control::JoinAck { accepted: true, secret, .. } => {
                joined = true;
                while out.acp.try_recv().is_ok() {}
                while out.llm.try_recv().is_ok() {}
                while out.script.try_recv().is_ok() {}
                while out.secret.try_recv().is_ok() {}
                on(Event::Joined { secret });
            }
            Control::JoinAck { accepted: false, reason, .. } => {
                let _ = link.close(None).await;
                return Ok(Outcome::Denied(reason.unwrap_or_else(|| "denied at the hub".into())));
            }
            Control::Revoke { reason } => {
                let _ = link.close(None).await;
                return Ok(Outcome::Revoked(reason));
            }
            Control::Close { reason } if joined || held => return Ok(Outcome::Closed(reason)),
            Control::Close { reason } => {
                return Ok(Outcome::Refused(reason.unwrap_or_else(|| "closed without a reason".into())));
            }
            Control::Hello(_) | Control::Ping { .. } | Control::Pong { .. } => {}
        }
    }
}
