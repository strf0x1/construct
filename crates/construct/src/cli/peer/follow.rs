//! The peer's link-follow loop: dial, join, relay events, redial after a lost
//! link, and resolve pending secret prompts when the link ends.

use super::secret;
use construct_core::acp::server::Input;
use construct_core::wake::Delivery;
use construct_peer::gateway::Relay;
use construct_peer::join::{self, Event, Outbox, Outcome};
use construct_peer::{Backoff, Hello, PublicKey, WireError};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

use super::scripts::Answers;

/// Follow the hub, redialing after a lost link once this peer has joined or
/// been held for approval, until an outcome that ends the peer.
#[expect(clippy::too_many_arguments, reason = "one call site; each is a distinct piece of the peer's state")]
pub(super) async fn run(
    url: &str,
    key: &construct_peer::Keypair,
    hub: PublicKey,
    hello: &mut Hello,
    id: &str,
    joined_before: bool,
    to_agent: &mpsc::UnboundedSender<Input>,
    relay: &Relay,
    hooks: &mpsc::Sender<Delivery>,
    answers: &Answers,
    secret_bridge: &Arc<secret::Bridge>,
    outbox: &mut Outbox,
) -> Result<Outcome, WireError> {
    let mut backoff = Backoff::new(Duration::from_millis(250), Duration::from_secs(15));
    let mut joined = joined_before;
    // Held for approval on some link, never joined: the hub knows this
    // peer is coming, so a lost link is redialed for a new code.
    let mut held = false;
    loop {
        let mut joined_now = false;
        let mut held_now = false;
        let got = join::run(url, key, hub, hello, outbox, |event| match event {
            Event::Waiting { code } => {
                held_now = true;
                eprintln!("peer: waiting for approval at the hub; code {code} (it must match what the hub shows)");
            }
            Event::Joined { secret } => {
                joined_now = true;
                relay.linked();
                secret_bridge.linked(secret);
                eprintln!("peer: joined the hub as {id}");
            }
            Event::Acp(line) => {
                let _ = to_agent.send(Input::Line(line));
            }
            Event::Llm(frame) => relay.deliver(frame),
            Event::Wake(w) => {
                let d =
                    Delivery { id: w.id, trigger: w.trigger, summary: w.summary, data: w.data, dedup_key: w.dedup_key };
                if hooks.try_send(d).is_err() {
                    eprintln!("peer: a webhook from the hub was dropped: too many waiting");
                }
            }
            Event::Script { id, op } => answers.answer(id, op),
            Event::Secret(msg) => secret_bridge.receive(msg),
        })
        .await;
        // Model calls in flight on that link are cut; new ones wait for the next.
        relay.unlinked();
        secret_bridge.unlinked();
        if joined_now {
            joined = true;
            backoff.reset();
            hello.spend_join_token();
        } else if held_now {
            held = true;
            backoff.reset();
        }
        // A held link that ends was never approved: its code is void, and the
        // redial shows a new one.
        let again = if joined { "reconnecting" } else { "redialing for a new approval code" };
        match got {
            Ok(Outcome::Lost(why)) if joined || held => eprintln!("peer: lost the hub ({why}); {again}"),
            Ok(Outcome::Closed(why)) if joined || held => {
                eprintln!("peer: the hub closed the link ({}); {again}", why.as_deref().unwrap_or("no reason"));
            }
            Err(e) if joined || held => eprintln!("peer: cannot reach the hub ({e}); retrying"),
            other => return other,
        }
        if joined {
            // The hub's attachment is over; the agent keeps working for the next.
            let _ = to_agent.send(Input::Detached);
        }
        tokio::time::sleep(backoff.next_delay()).await;
    }
}
