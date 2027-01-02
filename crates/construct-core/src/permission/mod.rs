//! Asking the person at the keyboard before a tool goes past its boundary, and
//! remembering the answer.
//!
//! One channel serves every kind of question: a tool call blocked by the
//! sandbox (a file tool, or a shell command that failed with a Landlock
//! denial), and a frozen developer operation. A question is a [`Request`];
//! whoever can reach the user implements [`Ask`] (the TUI and an ACP client
//! do; headless runs get [`NoAsk`], which denies, as they always have).
//!
//! The design choice: [`Perms`] sits between the two and is the only place an
//! answer takes effect: it checks what is already granted (the session, then
//! config), asks only when it must, applies the answer (once, for the session,
//! or written to `config.toml`), and records it.

pub mod classify;
mod config;
mod grants;
mod named;
mod operation;
mod paths;
mod perms;
mod persist;
pub mod risk;
mod rules;
mod sudo;

pub use config::CONFIG_EDIT;
pub use grants::{in_construct_home, protected, reaches_protected};
pub use named::{Outside, PolicyTools, hides_errors, outside, settings};
pub use paths::{NOT_WRITABLE, blocked_in};
pub(crate) use perms::OWN_PERMISSIONS;
pub use perms::{Perms, ShellReadSplit};
pub use persist::add_wake;
pub use risk::{Bucket, Risk};
pub use rules::{RuleOutcome, Rules};
pub use sudo::{SecretPrompt, SecretReply, SudoAsk, SudoPrompt};

use serde::{Deserialize, Serialize};

/// What a path is wanted for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access {
    Read,
    Write,
}

impl Access {
    pub fn word(self) -> &'static str {
        match self {
            Access::Read => "read",
            Access::Write => "write",
        }
    }
}

/// A tool wants a path the sandbox keeps it from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathAsk {
    pub tool: String,
    pub access: Access,
    /// Real paths, as the sandbox sees them.
    pub paths: Vec<String>,
    /// The folder holding the one path asked about, when approving the
    /// folder is a sound choice (see `grants::folder_for`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// What the tool was doing (a shell command).
    #[serde(default)]
    pub detail: String,
    /// Approving runs the whole call again (a shell command found out too late).
    #[serde(default)]
    pub rerun: bool,
    /// Asked before a shell command runs, for the paths it names (#64).
    #[serde(default)]
    pub ahead: bool,
    /// A write where the user's own shell runs commands from, outside the
    /// sandbox (`grants::runs_outside`): only `Once` and `Deny` are offered,
    /// since a lasting grant would be a way out of the sandbox (#554).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub once_only: bool,
}

/// A frozen developer operation or brokered GitHub write awaiting explicit approval.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationAsk {
    pub operation: String,
    pub scope: String,
    /// The complete frozen execution plan, without credentials.
    pub detail: String,
    /// What allowing it does, shown above the plan. `None` is a developer
    /// operation: host authentication outside the shell sandbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headline: Option<String>,
    /// When set, `Session` remembers this grant key (e.g. `"gh:write:owner/repo"`)
    /// instead of requiring exact-plan equality on `detail` (#496).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_key: Option<String>,
    /// When `true` alongside `grant_key`, `Always` is offered and persists
    /// `grant_key` to `[github] allow` in `config.toml` (#496).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub persist: bool,
    /// When `true`, only `Once` and `Deny` are offered (dangerous operations
    /// that can never be granted for the session or persisted, #496).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub once_only: bool,
    /// `detail` is a diff (`+`/`-` lines), drawn in diff colors (#555).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub diff: bool,
    /// Secret names approving it sends somewhere new, shown in bold (#555).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<String>,
}

/// A shell command flagged by the risk analyzer or a `[permissions] ask` rule (#451).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandAsk {
    pub command: String,
    /// Why the command was flagged (e.g. `"git reset --hard"`, `"matched ask rule: ..."`).
    pub reason: String,
    /// Triage bucket (`"catastrophic"`, `"gray"`, `"strict"`, `"rule"`).
    pub bucket: String,
    pub cwd: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Path(PathAsk),
    Operation(OperationAsk),
    Command(CommandAsk),
    Sudo(SudoAsk),
}

impl Request {
    /// The answers on offer, in the order shown. Nothing is offered that the
    /// answer couldn't deliver: an exact operation's or command's grant is
    /// never written down, while scoped persistable grants (`persist`) offer
    /// `Always` and dangerous ones (`once_only`, an operation's or a path's)
    /// offer only `Once` and `Deny`.
    pub fn offers(&self) -> Vec<Verdict> {
        use Verdict::{Always, Deny, Once, Session};
        match self {
            Request::Operation(o) if o.once_only => vec![Once, Deny],
            Request::Operation(o) if o.persist && o.grant_key.is_some() => vec![Once, Session, Always, Deny],
            Request::Operation(_) | Request::Command(_) => vec![Once, Session, Deny],
            Request::Path(p) if p.once_only => vec![Once, Deny],
            Request::Path(_) => vec![Once, Session, Always, Deny],
            Request::Sudo(_) => vec![Deny],
        }
    }

    /// The folder on offer, if there is one.
    pub fn folder(&self) -> Option<&str> {
        match self {
            Request::Path(p) => p.folder.as_deref(),
            Request::Operation(_) | Request::Command(_) | Request::Sudo(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// This one call only.
    Once,
    /// Until the session ends.
    Session,
    /// Written to `config.toml`.
    Always,
    Deny,
    /// The question stopped mattering (the turn was interrupted).
    Cancel,
}

impl Verdict {
    pub fn allows(self) -> bool {
        matches!(self, Verdict::Once | Verdict::Session | Verdict::Always)
    }

    pub fn word(self) -> &'static str {
        match self {
            Verdict::Once => "once",
            Verdict::Session => "session",
            Verdict::Always => "always",
            Verdict::Deny => "deny",
            Verdict::Cancel => "cancelled",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    pub verdict: Verdict,
    /// Grant the request's `folder` rather than the path itself.
    #[serde(default)]
    pub folder: bool,
}

impl Decision {
    pub const DENY: Decision = Decision { verdict: Verdict::Deny, folder: false };
    pub const CANCEL: Decision = Decision { verdict: Verdict::Cancel, folder: false };
}

/// Whoever can put a question to the user.
#[async_trait::async_trait]
pub trait Ask: Send + Sync {
    async fn ask(&self, req: Request) -> Decision;
    /// Present a masked secret-input prompt (e.g. `Request::Sudo`). Only the
    /// local TUI implements this; headless (`NoAsk`) and ACP (`ClientAsk`)
    /// inherit `Unsupported` so `sudo` refuses cleanly without prompting.
    async fn ask_secret(&self, _req: SudoAsk) -> SecretReply {
        SecretReply::Unsupported
    }
    /// False when nobody will answer, so the caller denies without recording
    /// a decision nobody made.
    fn interactive(&self) -> bool {
        true
    }
    /// True when this front end supports interactive secret-input prompts.
    fn supports_secret(&self) -> bool {
        false
    }
}

/// Headless: the answer is no, as it was before there was a question.
pub struct NoAsk;

#[async_trait::async_trait]
impl Ask for NoAsk {
    async fn ask(&self, _: Request) -> Decision {
        Decision::DENY
    }
    fn interactive(&self) -> bool {
        false
    }
}
