//! The TUI's half of the question channel: [`Prompt`] is a question waiting
//! for a key, [`PromptQueue`] owns the FIFO queue and key handling, and
//! [`TuiAsk`] is how the agent's `Perms` puts one on screen.
//!
//! The design choice: the reply is a oneshot whose receiver lives inside the
//! asking tool call. If the call is cancelled the receiver is dropped, the
//! sender reports `is_closed`, and the UI removes the prompt: nothing has to
//! tell the UI a question went stale.

mod diff;
mod draw;
mod queue;
pub(crate) mod sudo;

pub(crate) use queue::{AskOutcome, PromptQueue};

use crate::theme::GRACE;
use construct_core::permission::{Ask, Decision, Request, SecretReply, SudoAsk, Verdict};
use std::cell::Cell;
use std::time::Instant;
use tokio::sync::{mpsc, oneshot};
use zeroize::{Zeroize, Zeroizing};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Choice {
    Once,
    Session,
    Always,
    Deny,
}

impl Choice {
    pub(super) fn key(self) -> char {
        match self {
            Choice::Once => 'y',
            Choice::Session => 's',
            Choice::Always => 'a',
            Choice::Deny => 'n',
        }
    }

    /// The compact word the footer legend shows for this choice (#515).
    pub(super) fn word(self) -> &'static str {
        match self {
            Choice::Once => "once",
            Choice::Session => "session",
            Choice::Always => "always",
            Choice::Deny => "deny",
        }
    }

    fn of(v: Verdict) -> Option<Choice> {
        match v {
            Verdict::Once => Some(Choice::Once),
            Verdict::Session => Some(Choice::Session),
            Verdict::Always => Some(Choice::Always),
            Verdict::Deny => Some(Choice::Deny),
            Verdict::Cancel => None,
        }
    }

    fn verdict(self) -> Verdict {
        match self {
            Choice::Once => Verdict::Once,
            Choice::Session => Verdict::Session,
            Choice::Always => Verdict::Always,
            Choice::Deny => Verdict::Deny,
        }
    }
}

enum Reply {
    Decision(oneshot::Sender<Decision>),
    Secret(oneshot::Sender<SecretReply>),
}

impl Reply {
    fn is_closed(&self) -> bool {
        match self {
            Self::Decision(tx) => tx.is_closed(),
            Self::Secret(tx) => tx.is_closed(),
        }
    }
}

pub(crate) struct Prompt {
    pub(super) request: Request,
    reply: Option<Reply>,
    shown: Instant,
    /// Grant the folder rather than the path (a path request that has one).
    pub(super) folder: bool,
    pub(super) selected: usize,
    pub(super) scroll: usize,
    pub(super) scroll_limit: Cell<usize>,
    /// Masked password buffer for `Request::Sudo`, automatically zeroized on drop.
    pub(super) secret_input: Zeroizing<String>,
}

impl Prompt {
    pub(crate) fn new(request: Request, reply: oneshot::Sender<Decision>) -> Self {
        Self {
            request,
            reply: Some(Reply::Decision(reply)),
            shown: Instant::now(),
            folder: false,
            selected: 0,
            scroll: 0,
            scroll_limit: Cell::new(0),
            secret_input: Zeroizing::new(String::new()),
        }
    }

    pub(crate) fn new_secret(request: SudoAsk, reply: oneshot::Sender<SecretReply>) -> Self {
        Self {
            request: Request::Sudo(request),
            reply: Some(Reply::Secret(reply)),
            shown: Instant::now(),
            folder: false,
            selected: 0,
            scroll: 0,
            scroll_limit: Cell::new(0),
            secret_input: Zeroizing::new(String::new()),
        }
    }

    pub(super) fn is_sudo(&self) -> bool {
        matches!(self.request, Request::Sudo(_))
    }

    /// What can be answered, in the order shown (`Request::offers`).
    pub(super) fn choices(&self) -> Vec<Choice> {
        self.request.offers().into_iter().filter_map(Choice::of).collect()
    }

    /// The folder on offer, if there is one.
    pub(super) fn folder_offered(&self) -> Option<&str> {
        self.request.folder()
    }

    pub(super) fn ready(&self) -> bool {
        self.shown.elapsed() >= GRACE
    }

    /// The asker gave up (its call was cancelled).
    pub(super) fn stale(&self) -> bool {
        self.reply.as_ref().is_none_or(Reply::is_closed)
    }

    pub(super) fn toggle_folder(&mut self) {
        if self.folder_offered().is_some() {
            self.folder = !self.folder;
            self.scroll = 0; // the content swaps; read it from the top
        }
    }

    /// Send the answer; what to say about it in the transcript.
    pub(super) fn answer(&mut self, verdict: Verdict) -> String {
        self.secret_input.zeroize();
        match self.reply.take() {
            Some(Reply::Decision(r)) => {
                let decision = Decision { verdict, folder: self.folder && self.folder_offered().is_some() };
                let _ = r.send(decision);
            }
            Some(Reply::Secret(r)) => {
                let msg = if verdict == Verdict::Cancel { SecretReply::Cancelled } else { SecretReply::Denied };
                let _ = r.send(msg);
            }
            None => {}
        }
        let what = self.summary();
        let how = match verdict {
            Verdict::Once => "allowed once",
            Verdict::Session => "allowed for this session",
            Verdict::Always => "always allowed (saved to config.toml)",
            Verdict::Deny => "denied",
            Verdict::Cancel => "cancelled",
        };
        format!("{how}: {what}")
    }

    /// Submit the typed password for `Request::Sudo`, zeroizing the prompt's own buffer.
    pub(super) fn submit_secret(&mut self) -> String {
        let secret = std::mem::take(&mut self.secret_input);
        if let Some(Reply::Secret(r)) = self.reply.take() {
            let _ = r.send(SecretReply::Secret(secret));
        }
        format!("authenticating: {}", self.summary())
    }

    pub(super) fn choose(&mut self, c: Choice) -> String {
        self.answer(c.verdict())
    }

    /// One line on what was asked, for the transcript.
    fn summary(&self) -> String {
        match &self.request {
            Request::Path(p) => {
                let target = match (self.folder, &p.folder) {
                    (true, Some(f)) => f.clone(),
                    _ => p.paths.join(", "),
                };
                format!("{} access to {target} for {}", p.access.word(), p.tool)
            }
            Request::Operation(o) => format!("{} ({})", o.operation, o.scope),
            Request::Command(c) => {
                format!("command ({}): {}", c.bucket, construct_core::text::truncate(&c.command, 80))
            }
            Request::Sudo(s) => {
                let clean = sudo::sanitize_text(&s.argv.join(" "));
                format!("sudo {}", construct_core::text::truncate(&clean, 80))
            }
        }
    }
}

/// What `Perms` asks through.
pub(crate) struct TuiAsk {
    pub(crate) tx: mpsc::UnboundedSender<Prompt>,
}

#[async_trait::async_trait]
impl Ask for TuiAsk {
    async fn ask(&self, request: Request) -> Decision {
        let (reply, answer) = oneshot::channel();
        if self.tx.send(Prompt::new(request, reply)).is_err() {
            return Decision::DENY;
        }
        // A prompt dropped unanswered (the UI went away) is not a yes.
        answer.await.unwrap_or(Decision::CANCEL)
    }

    async fn ask_secret(&self, request: SudoAsk) -> SecretReply {
        let (reply, answer) = oneshot::channel();
        if self.tx.send(Prompt::new_secret(request, reply)).is_err() {
            return SecretReply::Denied;
        }
        answer.await.unwrap_or(SecretReply::Cancelled)
    }

    fn supports_secret(&self) -> bool {
        true
    }
}
