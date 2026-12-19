//! The hub's control socket: newline-delimited JSON over a `0600` unix socket
//! inside `$CONSTRUCT_HOME` (#360).
//!
//! Any number of clients (TUIs, `construct hub status`, `construct build`
//! and the coordinator's `peer` tool) attach at once; each line is one request and
//! gets one response line. Most are answered at once under the hub's lock; a
//! request a peer must answer (a wake script push, #421) is answered when the
//! peer does (`Reply::Later`), without holding the lock or other clients up. The socket is made `0600` right after bind; the
//! moment between is covered by the home's `0700` (ADR 0021), which keeps
//! other users from reaching the path at all. (Narrowing the umask instead
//! would be process-wide and race the hub's other threads.)

use crate::invite::InviteReply;
use crate::status::Status;
use crate::view::{FeedCursor, SessionView};
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::pin::Pin;

mod socket;
pub use socket::{bind, request, serve};

/// The script vocabulary a control client needs (#421), so the binary's
/// `hub` feature names no peer wire crate.
pub use construct_peer::script::{
    Kind as ScriptKind, SOURCE_MAX as SCRIPT_MAX, Script, check_name as check_script_name,
};

/// Longest request line a client may send: room for a wake script push
/// (`construct_peer::script::SOURCE_MAX`) even when JSON escaping doubles it.
pub const MAX_LINE: u64 = 1024 * 1024;

/// What a client asks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// The hub and its peers.
    Status,
    /// Close every peer link and exit.
    Stop,
    /// Open an `expected` slot for `id` with a fresh single-use join token.
    Invite {
        id: String,
        ttl_secs: u64,
        /// The URL to print in the command (default: the hub's own).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
    },
    /// Pin the key of the join waiting under `id`.
    Approve { id: String },
    /// Turn away the join waiting under `id`.
    Deny { id: String },
    /// Revoke `id`: its key is refused from now on and a live link is told.
    Revoke { id: String },
    /// Let unknown ids wait for approval for `secs` (0 closes the window).
    Pair { secs: u64 },
    /// Send `text` to pinned peer `id`'s session (#362); answered at once,
    /// while the turn runs. Sent when the peer attaches if it is away.
    /// With `session`, prompts that wake lane instead of the interactive one.
    Prompt {
        id: String,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
    },
    /// Cancel the turn running on `id`, in `session` if given (a wake lane,
    /// #418), else in its interactive session. `by` records who initiated the
    /// cancel (`"user"` from TUI/CLI, `"tool"` from the coordinator's `peer` tool).
    Cancel {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<String>,
    },
    /// Use `model` for `id`'s hub-proxied model calls in place of the one it
    /// sends; `None` clears the override (#390). Answered with the status.
    Model {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
    /// Start a fresh session for pinned peer `id` (#540): close the one it
    /// runs now — cancelling any turn in it — and open a new one with the
    /// next prompt. Wake lanes are untouched. Refused while a prompt is
    /// still running, as the local `/new` refuses a busy turn.
    New { id: String },
    /// `id`'s session as the hub holds it: turn, transcript, questions, and
    /// its wake lanes; with `session`, that wake lane instead (#418). When
    /// `feed` is set, the response also carries structured `EventFeed` deltas
    /// after that cursor.
    Session {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feed: Option<FeedCursor>,
    },
    /// Answer `id`'s pending `sudo` secret prompt `request` (#519). The
    /// password rides only this local `0600` control socket; the hub forwards
    /// it once to the peer's `secret` channel and never stores or echoes it.
    SecretAnswer { id: String, request: u64, answer: SecretAnswer },
    /// Answer `id`'s open permission question `question` (1-based; may be
    /// left out when only one is open) with option `option`.
    Answer {
        id: String,
        option: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        question: Option<usize>,
        /// The question's title as the asker saw it: refused if the open
        /// question at that place is another one by now (#365).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// The session asking (#418): `question` then counts within it.
        /// Left out, it counts within the peer-wide list `status` shows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session: Option<String>,
    },
    /// Make `source` connected peer `id`'s script `name` (#421);
    /// answered once the peer has loaded it, or with why it did not.
    ScriptPush {
        id: String,
        name: String,
        source: String,
        #[serde(default)]
        kind: ScriptKind,
    },
    /// Connected peer `id`'s scripts of `kind` and their load status.
    ScriptList {
        id: String,
        #[serde(default)]
        kind: ScriptKind,
    },
    /// Delete connected peer `id`'s script `name` of `kind`.
    ScriptRemove {
        id: String,
        name: String,
        #[serde(default)]
        kind: ScriptKind,
    },
}

/// What a human answered a peer's `sudo` secret prompt with (`Debug` never
/// prints the password).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SecretAnswer {
    Secret { password: String },
    Deny,
    Cancel,
}

impl std::fmt::Debug for SecretAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Secret { .. } => f.write_str("Secret(<redacted>)"),
            Self::Deny => f.write_str("Deny"),
            Self::Cancel => f.write_str("Cancel"),
        }
    }
}

/// The answer to one request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Box<Status>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite: Option<InviteReply>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<Box<SessionView>>,
    /// A peer's wake scripts (#421).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scripts: Option<Vec<Script>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// How a request is answered: now, or once a peer has.
pub enum Reply {
    Now(Response),
    Later(Pin<Box<dyn Future<Output = Response> + Send>>),
}

impl From<Response> for Reply {
    fn from(r: Response) -> Self {
        Self::Now(r)
    }
}

impl Response {
    #[must_use]
    pub fn ok() -> Self {
        Self { ok: true, status: None, invite: None, session: None, scripts: None, error: None }
    }

    #[must_use]
    pub fn status(s: Status) -> Self {
        Self { status: Some(Box::new(s)), ..Self::ok() }
    }

    #[must_use]
    pub fn session(v: SessionView) -> Self {
        Self { session: Some(Box::new(v)), ..Self::ok() }
    }

    #[must_use]
    pub fn scripts(s: Vec<Script>) -> Self {
        Self { scripts: Some(s), ..Self::ok() }
    }

    #[must_use]
    pub fn invite(i: InviteReply) -> Self {
        Self { invite: Some(i), ..Self::ok() }
    }

    /// `ok` for `Ok(())`, the error's text otherwise.
    #[must_use]
    pub fn of(r: anyhow::Result<()>) -> Self {
        r.map_or_else(|e| Self::error(format!("{e:#}")), |()| Self::ok())
    }

    #[must_use]
    pub fn error(e: impl Into<String>) -> Self {
        Self { ok: false, error: Some(e.into()), ..Self::ok() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_answer_debug_redacts_the_password() {
        let a = SecretAnswer::Secret { password: "pw42".into() };
        let req = Request::SecretAnswer { id: "pi".into(), request: 1, answer: a.clone() };
        let shown = format!("{a:?} {req:?}");
        assert!(!shown.contains("pw42"), "{shown}");
        assert!(shown.contains("Secret(<redacted>)"), "{shown}");
    }
}
