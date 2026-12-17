//! The `secret` channel's vocabulary (#519): a peer asks the hub's local
//! human to authenticate one `sudo` invocation and gets the password (or a
//! denial/cancellation) back.
//!
//! The design choice: this channel sits outside the `sprawlcommons-acp`
//! contract, like `llm`, `wake` and `script` (ADR 0072, ADR 0096). Secrets
//! cross only an encrypted, pinned construct-to-construct link, never an ACP
//! line that a transcript, status view or agent could mistake for content.

use crate::envelope::{Channel, Envelope};
use crate::error::WireError;
use construct_core::permission::SudoAsk;
use serde::{Deserialize, Serialize};
use std::fmt;

/// One message on the `secret` channel.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Msg {
    /// Peer to hub: a `sudo` invocation needs authentication; `id` names the
    /// answer the peer is waiting for.
    Prompt { id: u64, ask: SudoAsk },
    /// Peer to hub: the invocation was cancelled before an answer arrived.
    Cancel { id: u64 },
    /// Hub to peer: the human's answer to prompt `id`.
    Answer { id: u64, reply: Reply },
}

/// The human's reply to a secret prompt. `Debug` never prints the password.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reply {
    Secret { password: String },
    Denied,
    Cancelled,
    Unsupported,
}

impl fmt::Debug for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Secret { .. } => f.write_str("Secret(<redacted>)"),
            Self::Denied => f.write_str("Denied"),
            Self::Cancelled => f.write_str("Cancelled"),
            Self::Unsupported => f.write_str("Unsupported"),
        }
    }
}

impl fmt::Debug for Msg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Prompt { id, ask } => f.debug_struct("Prompt").field("id", id).field("ask", ask).finish(),
            Self::Cancel { id } => f.debug_struct("Cancel").field("id", id).finish(),
            Self::Answer { id, reply } => f.debug_struct("Answer").field("id", id).field("reply", reply).finish(),
        }
    }
}

impl Msg {
    /// This message as an envelope on `Channel::Secret`.
    pub fn encode(&self) -> Result<Envelope, WireError> {
        let bytes = serde_json::to_vec(self).map_err(|e| WireError::Protocol(format!("encode secret: {e}")))?;
        Ok(Envelope::new(Channel::Secret, bytes))
    }

    /// Read a `secret` envelope back.
    pub fn decode(env: &Envelope) -> Result<Self, WireError> {
        if env.channel != Channel::Secret {
            return Err(WireError::Protocol(format!("expected secret channel, got {:?}", env.channel)));
        }
        serde_json::from_slice(&env.bytes).map_err(|e| WireError::Protocol(format!("decode secret: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask() -> SudoAsk {
        SudoAsk {
            argv: vec!["id".into()],
            command: vec!["id".into()],
            target_user: None,
            target_group: None,
            cwd: "/tmp".into(),
            attempt: 1,
            max_attempts: 3,
            notice: None,
        }
    }

    #[test]
    fn messages_round_trip_on_tag_6_and_debug_redacts_the_password() {
        let msgs = [
            Msg::Prompt { id: 1, ask: ask() },
            Msg::Cancel { id: 1 },
            Msg::Answer { id: 1, reply: Reply::Secret { password: "pw42".into() } },
            Msg::Answer { id: 2, reply: Reply::Denied },
            Msg::Answer { id: 3, reply: Reply::Cancelled },
            Msg::Answer { id: 4, reply: Reply::Unsupported },
        ];
        for m in msgs {
            let env = m.encode().unwrap();
            assert_eq!((env.channel, env.channel.as_byte()), (Channel::Secret, 6));
            assert_eq!(Msg::decode(&env).unwrap(), m);
            assert!(Msg::decode(&Envelope::new(Channel::Acp, env.bytes.clone())).is_err());
        }
        assert_eq!(Channel::from_byte(6).unwrap(), Channel::Secret);
        let secret = Msg::Answer { id: 1, reply: Reply::Secret { password: "pw42".into() } };
        let shown = format!("{secret:?}");
        assert!(!shown.contains("pw42"), "{shown}");
        assert!(shown.contains("Secret(<redacted>)"), "{shown}");
        assert!(Msg::decode(&Envelope::new(Channel::Secret, b"nope".to_vec())).is_err());
    }
}
