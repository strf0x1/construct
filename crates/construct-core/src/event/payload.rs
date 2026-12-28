//! Payloads that rows and events carry, as plain data: the job rows
//! (`job_start`, `job_end`, `jobs_delivered`) and what a compaction cut did to
//! the view. They live here so `event` depends on nothing in `jobs` or
//! `compact`; the behavior that goes with them (`Status::wakes`,
//! `Info::report`, planning and applying cuts) stays in those modules, where
//! ADR 0026 lists the wake sources.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// How a session began: interactively (the default, omitted on `Head`) or from
/// a wake trigger (`SessionOrigin::Wake`). Modeled on `fork_of` (ADR 0067,
/// ADR 0079).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionOrigin {
    Interactive,
    Wake { source: String, trigger: String },
}

/// One wake event recorded in a session's journal (`wake_received`, ADR 0079).
/// Generic over source kind so adding a wake source never adds an `Event`
/// variant.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WakeReceived {
    pub id: String,
    pub kind: String,
    pub source: String,
    #[serde(default)]
    pub untrusted: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub summary: String,
    #[serde(default)]
    pub data: Value,
    /// The trigger's operator-authored instruction, kept so a wake recovered
    /// on resume reaches the model as it would have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

/// What the session's turns go to from here (`model`): the model, the limits
/// its catalog entry (or the defaults) gave it, and the reasoning effort the
/// main loop asks for (ADR 0082). Effort is absent when it is the provider's.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelSwitch {
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    pub context_window: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "crate::llm::Effort::is_default")]
    pub effort: crate::llm::Effort,
}

/// One model request: the serialized body's output cap, with `None` when no
/// `max_tokens` was sent. The event tag and fields retain the struct-variant
/// JSON shape.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    pub model: String,
    pub bytes: u64,
    pub n_tools: u64,
    pub tools: Vec<String>,
    /// The output cap in the serialized body; `None` means none was sent.
    #[serde(default)]
    pub max_tokens: Option<u64>,
}

/// One batch of wakes handed to the model at a turn boundary (`wakes_delivered`,
/// ADR 0079). Carries the model-facing message verbatim for resume replay.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WakesDelivered {
    pub ids: Vec<String>,
    pub kind: String,
    pub source: String,
    #[serde(default)]
    pub untrusted: bool,
    #[serde(default)]
    pub data: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<crate::llm::Message>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Shell,
    /// A delegated child: only in journals from before delegation was
    /// removed (#294), kept so their job rows still read.
    Delegate,
    /// Work running somewhere else that a tool crate waits on (a peer's turn,
    /// #366): the body only watches it and reports how it ended.
    Remote,
    /// A wake the agent set for this session (`wake` tool, #421): ends each
    /// time its trigger fires, with the fenced event as output.
    Wake,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Running,
    /// The previous process stopped before recording a completion.
    Interrupted,
    /// Ended on its own and well: a command that exited 0.
    Completed,
    /// Ended on its own and badly: a nonzero exit.
    Failed,
    /// Stopped at its time limit.
    Timeout,
    /// Stopped by the model, the user or quitting.
    Cancelled,
    /// Remote work paused on a question only a human may answer (#366): the
    /// job ends so the agent hears of it, and a new job watches the rest.
    Waiting,
}

/// A job at one moment, and the payload of its `job_end` row. It may still be
/// running (`check`); a row is written only once it is not.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Info {
    pub id: String,
    pub kind: Kind,
    /// The command: what the job is.
    pub label: String,
    pub status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<i32>,
    pub ms: u64,
    pub tail: String,
}

/// The payload of a `job_start` row.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Started {
    pub id: String,
    pub kind: Kind,
    pub label: String,
    /// The tool call that made it.
    pub call_id: String,
}

/// The payload of a `jobs_delivered` row: the model has these endings, either
/// because they rode in at a turn boundary (`via` "turn", with the `message`)
/// or because it read them itself (`via` "check"). What the journal says is
/// unconsumed is every wake-worthy ending no such row names.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Delivered {
    pub ids: Vec<String>,
    pub via: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<crate::llm::Message>,
}

/// What a refused summary spent its output on (#454): the reasoning the model
/// produced before the limit, so a loop can be told from long thinking
/// without the engine's log. Only a refusal records one.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SummaryRefusal {
    /// Characters of reasoning in the refused attempt.
    pub reasoning_chars: u64,
    /// Its last `REFUSAL_TAIL` bytes, cut on a char boundary.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reasoning_tail: String,
}

/// How much of a refused summary's reasoning the journal keeps.
pub const REFUSAL_TAIL: usize = 2000;

/// What a cut did to the view, enough to replay it on the same messages.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Cut {
    /// Call ids whose results became stubs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elide: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<Summary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Summary {
    /// Messages `1..upto` (after eliding) were replaced by the summary.
    pub upto: usize,
    pub text: String,
    /// The user's latest request, when it was among the replaced messages:
    /// pinned verbatim under the summary rather than paraphrased by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

/// A delegated ACP agent asked for permission (`session/request_permission`)
/// and the parent answered by the definition's `on_permission`. `decision`
/// is "allow", "reject" or "cancelled" (no option of the wanted kind).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Permission {
    pub tool_call_id: String,
    pub title: String,
    /// The kinds the child offered (`allow_once`, `reject_once`, ...).
    pub options: Vec<String>,
    pub decision: String,
    /// Who decided: "policy" (`on_permission`), "config" (`allow_kinds`),
    /// or the user's answer ("once", "session", "always", "cancelled").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub scope: String,
}

/// Token, latency, and cost accounting for one learning pass stage (#96).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LearnUsage {
    /// Stage name: "hybrid", "playbook", "workflow", "observe", "review", "curator", "scripts".
    pub stage: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(default)]
    pub calls: u32,
    #[serde(default)]
    pub prompt: u64,
    #[serde(default)]
    pub completion: u64,
    #[serde(default)]
    pub cached: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f64>,
    #[serde(default)]
    pub ms: u64,
    #[serde(default)]
    pub jev_calls: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills_written: Vec<String>,
}

impl LearnUsage {
    pub fn merge(&mut self, other: &LearnUsage) {
        if self.stage.is_empty() {
            self.stage.clone_from(&other.stage);
        }
        if self.model.is_empty() {
            self.model.clone_from(&other.model);
        }
        self.calls += other.calls;
        self.prompt += other.prompt;
        self.completion += other.completion;
        self.cached += other.cached;
        self.ms += other.ms;
        self.jev_calls += other.jev_calls;
        self.cost = match (self.cost, other.cost) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0.0) + b.unwrap_or(0.0)),
        };
        for s in &other.skills_written {
            if !self.skills_written.contains(s) {
                self.skills_written.push(s.clone());
            }
        }
    }
}
/// A tool another tool runs has started (#267, ADR 0080): live only, so the
/// UI can show it running under `parent`. Not journaled (`Event::durable`):
/// the `ChildTool` row it ends with is the record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChildToolStart {
    /// The model's tool call this one runs inside.
    pub parent: String,
    pub id: String,
    pub name: String,
    pub args: String,
}

/// One tool call a tool made through the catalog (a tool script's
/// `ctx.tools.call`, #417): journaled under the model's call it ran inside,
/// never shown to the model as a call of its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChildTool {
    /// The model's tool call this one ran inside.
    pub parent: String,
    pub id: String,
    pub name: String,
    pub args: String,
    pub ok: bool,
    /// The output, cut short for the journal.
    pub output: String,
    pub ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}
