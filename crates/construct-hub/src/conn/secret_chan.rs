//! Incoming `secret` channel frames for one peer link (#519): store a pending
//! sudo prompt (metadata only) for a pinned peer, dismiss it on cancel, and
//! deny a prompt that arrives while the link is not eligible.

use crate::state::{Hub, PendingSecret, Shared, lock};
use construct_peer::{Envelope, FrameStream, PeerLink, secret};

/// Handle one `secret` envelope. Returns `false` when replying failed and the
/// link task should stop.
pub(super) async fn receive<S: FrameStream>(
    link: &mut PeerLink<S>,
    hub: &Hub,
    id: &str,
    conn: u64,
    env: &Envelope,
) -> bool {
    let Ok(msg) = secret::Msg::decode(env) else { return true };
    match msg {
        secret::Msg::Prompt { id: req, ask } => {
            let accepted = {
                let mut s = lock(hub);
                let live = s.pinned(id) && s.online.get(id).is_some_and(|c| c.id == conn && c.waiting.is_none());
                if live && !s.secrets.contains_key(id) {
                    s.secrets.insert(id.to_string(), PendingSecret { conn, request: req, ask });
                    true
                } else {
                    false
                }
            };
            if !accepted {
                let deny = secret::Msg::Answer { id: req, reply: secret::Reply::Denied };
                if let Ok(env) = deny.encode()
                    && link.send(&env).await.is_err()
                {
                    return false;
                }
            }
        }
        secret::Msg::Cancel { id: req } => {
            let mut s = lock(hub);
            if s.secrets.get(id).is_some_and(|p| p.conn == conn && p.request == req) {
                s.secrets.remove(id);
            }
        }
        secret::Msg::Answer { .. } => {}
    }
    true
}

/// Send one secret answer on this link. Returns `false` when the link failed.
pub(super) async fn send<S: FrameStream>(link: &mut PeerLink<S>, msg: secret::Msg) -> bool {
    let Ok(env) = msg.encode() else { return true };
    link.send(&env).await.is_ok()
}

/// Drop a pending prompt when its link ends.
pub(super) fn forget(shared: &mut Shared, id: &str, conn: u64) {
    if shared.secrets.get(id).is_some_and(|p| p.conn == conn) {
        shared.secrets.remove(id);
    }
}
