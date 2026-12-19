//! The `script` channel's vocabulary (#421): the operator pushes, lists and
//! removes a peer's wake and tool scripts from the hub (`construct hub
//! script`), and the peer answers each request once.
//!
//! The design choice: unlike `wake`, this channel is request and reply. A
//! push is only done once the peer has compiled the script with the same
//! loader its hot reload uses, so the hub waits for the peer's answer (the
//! validation error, or the script's load status) instead of firing and
//! forgetting. Nothing is queued for a peer that is away: the hub refuses
//! the request. Each request carries an id the hub picks per link; a reply
//! names the request it answers. The channel sits outside the
//! `sprawlcommons-acp` contract, like `llm` and `wake` (ADR 0072).

use crate::envelope::{Channel, Envelope};
use crate::error::WireError;
use serde::{Deserialize, Serialize};

/// The largest script source a push carries, in bytes (the peer's reloader
/// has the same ceiling for a file on disk).
pub const SOURCE_MAX: usize = 256 << 10;

/// The longest script name.
const NAME_MAX: usize = 64;

/// One message on the `script` channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Msg {
    /// Hub to peer.
    Request { id: u64, op: Op },
    /// Peer to hub: the answer to request `id`.
    Reply { id: u64, reply: Reply },
}

/// Which scripts a `script` request targets: wake filters or tool scripts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// `$CONSTRUCT_HOME/scripts/wakes/`: event filters.
    #[default]
    Wake,
    /// `$CONSTRUCT_HOME/scripts/tools/`: named tools.
    Tool,
}

impl Kind {
    /// The directory under `$CONSTRUCT_HOME/scripts/` these live in.
    #[must_use]
    pub fn folder(self) -> &'static str {
        match self {
            Self::Wake => "wakes",
            Self::Tool => "tools",
        }
    }

    /// The noun for messages and errors.
    #[must_use]
    pub fn noun(self) -> &'static str {
        match self {
            Self::Wake => "wake",
            Self::Tool => "tool",
        }
    }
}

/// What the hub asks of the peer's scripts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// Validate `source` and, if it loads, make it `scripts/<kind>/<name>.js`.
    Push {
        #[serde(default)]
        kind: Kind,
        name: String,
        source: String,
    },
    /// Every script of `kind` with its load status.
    List {
        #[serde(default)]
        kind: Kind,
    },
    /// Delete `scripts/<kind>/<name>.js`.
    Remove {
        #[serde(default)]
        kind: Kind,
        name: String,
    },
}

/// The peer's answer: the scripts the request touched (all of them for
/// `List`), or why it was refused.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scripts: Vec<Script>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Reply {
    #[must_use]
    pub fn scripts(scripts: Vec<Script>) -> Self {
        Self { scripts, error: None }
    }

    #[must_use]
    pub fn error(e: impl Into<String>) -> Self {
        Self { scripts: Vec::new(), error: Some(e.into()) }
    }
}

/// One script and its load status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Script {
    pub name: String,
    /// A version of it is live (filtering events).
    pub live: bool,
    /// The newest version on disk failed to load, and why; with `live`, an
    /// earlier version runs on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A script name is a plain file stem: a letter or digit, then letters,
/// digits, `-` or `_`, at most 64 in all. Nothing that could name a path.
pub fn check_name(name: &str) -> Result<(), String> {
    let first_ok = name.chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
    let rest_ok = name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if first_ok && rest_ok && name.len() <= NAME_MAX {
        Ok(())
    } else {
        Err(format!(
            "{name:?} is not a script name: use a letter or digit, then letters, digits, `-` or `_` (at most {NAME_MAX})"
        ))
    }
}

impl Msg {
    /// This message as an envelope on `Channel::Script`.
    pub fn encode(&self) -> Result<Envelope, WireError> {
        let bytes = serde_json::to_vec(self).map_err(|e| WireError::Protocol(format!("encode script: {e}")))?;
        Ok(Envelope::new(Channel::Script, bytes))
    }

    /// Read a `script` envelope back.
    pub fn decode(env: &Envelope) -> Result<Self, WireError> {
        if env.channel != Channel::Script {
            return Err(WireError::Protocol(format!("expected script channel, got {:?}", env.channel)));
        }
        serde_json::from_slice(&env.bytes).map_err(|e| WireError::Protocol(format!("decode script: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_and_replies_round_trip_on_tag_5_and_nothing_else_reads_as_one() {
        let msgs = [
            Msg::Request {
                id: 1,
                op: Op::Push { kind: Kind::Wake, name: "gate".into(), source: "export const wake = {}\n".into() },
            },
            Msg::Request {
                id: 2,
                op: Op::Push { kind: Kind::Tool, name: "echo".into(), source: "export function run() {}\n".into() },
            },
            Msg::Request { id: 3, op: Op::List { kind: Kind::Wake } },
            Msg::Request { id: 4, op: Op::List { kind: Kind::Tool } },
            Msg::Request { id: 5, op: Op::Remove { kind: Kind::Tool, name: "echo".into() } },
            Msg::Reply { id: 1, reply: Reply::scripts(vec![Script { name: "gate".into(), live: true, error: None }]) },
            Msg::Reply { id: 2, reply: Reply::error("scripts are not supported in this build") },
        ];
        for m in msgs {
            let env = m.encode().unwrap();
            assert_eq!((env.channel, env.channel.as_byte()), (Channel::Script, 5));
            assert_eq!(Msg::decode(&env).unwrap(), m);
            assert!(Msg::decode(&Envelope::new(Channel::Wake, env.bytes.clone())).is_err());
        }
        assert_eq!(Channel::from_byte(5).unwrap(), Channel::Script);
        assert!(Msg::decode(&Envelope::new(Channel::Script, b"nope".to_vec())).is_err());
        // Old peers that omit `kind` still decode as wake requests.
        assert_eq!(serde_json::from_str::<Op>(r#"{"op":"list"}"#).unwrap(), Op::List { kind: Kind::Wake });
        assert_eq!(
            serde_json::from_str::<Op>(r#"{"op":"list","kind":"tool"}"#).unwrap(),
            Op::List { kind: Kind::Tool }
        );
    }

    #[test]
    fn only_a_plain_stem_is_a_script_name() {
        for ok in ["gate", "disk-alert", "a_1", "9"] {
            assert!(check_name(ok).is_ok(), "{ok}");
        }
        let long = "a".repeat(NAME_MAX + 1);
        for bad in ["", "../x", "a/b", ".hidden", "-x", "_x", "a.js", "a b", "é", long.as_str()] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }
}
