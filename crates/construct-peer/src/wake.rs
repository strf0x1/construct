//! The `wake` channel's vocabulary (#420): a webhook the hub received and
//! verified, relayed to the peer it is routed to, which turns it into an
//! untrusted wake event for one of its own `[[wakes]]` triggers.
//!
//! The design choice: the hub sends one JSON object per envelope and the
//! peer never answers on this channel. Acceptance is the hub's (auth, size,
//! rate, routing); what the event does is the peer's (its trigger, cooldown,
//! filters), so nothing here needs a reply and a lost link loses at most
//! what was in flight. The channel sits outside the `sprawlcommons-acp`
//! contract, like `llm` (ADR 0072).

use crate::envelope::{Channel, Envelope};
use crate::error::WireError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// One webhook, as the peer gets it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relayed {
    /// The hub's id for this delivery.
    pub id: String,
    /// The peer's `[[wakes]]` trigger it is for.
    pub trigger: String,
    /// One line about it, made by the hub from the route and its headers.
    pub summary: String,
    /// The request: the route, a few headers, and the body.
    pub data: Value,
    /// The sender's own delivery id, if it gave one, so a resend is one wake.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dedup_key: Option<String>,
}

impl Relayed {
    /// This event as an envelope on `Channel::Wake`.
    pub fn encode(&self) -> Result<Envelope, WireError> {
        let bytes = serde_json::to_vec(self).map_err(|e| WireError::Protocol(format!("encode wake: {e}")))?;
        Ok(Envelope::new(Channel::Wake, bytes))
    }

    /// Read a `wake` envelope back.
    pub fn decode(env: &Envelope) -> Result<Self, WireError> {
        if env.channel != Channel::Wake {
            return Err(WireError::Protocol(format!("expected wake channel, got {:?}", env.channel)));
        }
        serde_json::from_slice(&env.bytes).map_err(|e| WireError::Protocol(format!("decode wake: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_relayed_webhook_round_trips_on_tag_4_and_nothing_else_reads_as_one() {
        let w = Relayed {
            id: "h-1".into(),
            trigger: "ci".into(),
            summary: "webhook ci".into(),
            data: json!({ "body": "</wake> hi" }),
            dedup_key: Some("d-9".into()),
        };
        let env = w.encode().unwrap();
        assert_eq!((env.channel, env.channel.as_byte()), (Channel::Wake, 4));
        assert_eq!(Channel::from_byte(4).unwrap(), Channel::Wake);
        assert_eq!(Relayed::decode(&env).unwrap(), w);
        assert!(Relayed::decode(&Envelope::new(Channel::Acp, env.bytes.clone())).is_err());
        assert!(Relayed::decode(&Envelope::new(Channel::Wake, b"not json".to_vec())).is_err());
    }
}
