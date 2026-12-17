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
mod grants;
mod named;
mod operation;
mod paths;
mod perms;
mod persist;
pub mod risk;
mod rules;
mod sudo;

pub use grants::protected;
pub use named::{Outside, PolicyTools, outside};
pub use paths::{NOT_WRITABLE, blocked_in};
pub use perms::{Perms, ShellReadSplit};
pub use persist::add_wake;
pub use risk::{Bucket, Risk};
pub use rules::{RuleOutcome, Rules};

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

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

/// A `sudo` invocation awaiting masked password authentication in the local TUI (#519).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SudoAsk {
    /// Exact raw arguments passed to `sudo` (excluding `argv[0]`).
    pub argv: Vec<String>,
    /// Resolved command and its arguments (after sudo flags).
    pub command: Vec<String>,
    /// Target user if `-u` / `--user` was specified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_user: Option<String>,
    /// Target group if `-g` / `--group` was specified.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_group: Option<String>,
    /// Canonical working directory where `sudo` will run.
    pub cwd: String,
    /// 1-based attempt number (`1..=max_attempts`).
    pub attempt: u8,
    /// Maximum password attempts allowed before failing cleanly.
    pub max_attempts: u8,
    /// Optional retry notice shown on attempts > 1 (e.g. `"Incorrect password — try again"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
}

/// A pending peer-side `sudo` prompt: the peer's opaque request id and the
/// non-secret `SudoAsk` metadata (#519).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SudoPrompt {
    pub request: u64,
    pub ask: SudoAsk,
}

/// Reply to an interactive secret-input prompt (`Request::Sudo`).
///
/// Never implements `Serialize` and never prints its value in `Debug`; password
/// bytes are zeroized on drop via [`Zeroizing`].
pub enum SecretReply {
    /// Password entered by the user; zeroized on drop.
    Secret(Zeroizing<String>),
    /// User explicitly denied (e.g. pressed `Esc`).
    Denied,
    /// Active turn was cancelled (e.g. `Ctrl+C`).
    Cancelled,
    /// Front end does not support interactive secret prompts (headless, ACP, background).
    Unsupported,
}

impl std::fmt::Debug for SecretReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Secret(_) => f.write_str("Secret(<redacted>)"),
            Self::Denied => f.write_str("Denied"),
            Self::Cancelled => f.write_str("Cancelled"),
            Self::Unsupported => f.write_str("Unsupported"),
        }
    }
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

/// A non-ACP transport that can put a `sudo` secret prompt to the human
/// (peer links, #519). The ACP `session/request_permission` path never
/// carries passwords.
#[async_trait::async_trait]
pub trait SecretPrompt: Send + Sync {
    /// Ask for one `sudo` invocation; secrets never cross this trait's
    /// serialized forms or logs.
    async fn ask_sudo(&self, req: SudoAsk) -> SecretReply;
    /// True when the transport is currently able to reach the human.
    fn available(&self) -> bool;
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
