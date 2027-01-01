//! `construct doctor`: whether a model, its chat template and its server work
//! together the way an agent needs (proposal 9, ADR 0109).
//!
//! The design choice: a probe judges facts the server states, token counts and
//! finish reasons, over what the model says wherever it can, so a weak model
//! does not fail a check of its template. A verdict is a pure function of the
//! replies (`verdict`), and one that cannot be reached is `unknown`, never a
//! pass. Requests go through `llm::Client`, so what is tested is what a session
//! sends.

mod calls;
mod probes;
mod verdict;

use crate::config::{Effort, Reasoning};
use crate::llm::{Client, Completion, Message, Request};
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Warn,
    Fail,
    /// The server did not say enough to judge.
    Unknown,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warn => "WARN",
            Self::Fail => "FAIL",
            Self::Unknown => "unknown",
        }
    }
}

/// What one probe found.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    pub probe: &'static str,
    pub status: Status,
    pub detail: String,
    /// Settings for this model's entry that work around it, as TOML lines.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggest: Option<&'static str>,
}

impl Finding {
    fn new(probe: &'static str, status: Status, detail: impl Into<String>) -> Self {
        Self { probe, status, detail: detail.into(), suggest: None }
    }

    fn suggest(self, toml: &'static str) -> Self {
        Self { suggest: Some(toml), ..self }
    }
}

/// Every finding, and what asking cost.
#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub findings: Vec<Finding>,
    pub requests: u32,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

/// One doctor run's client and running cost.
struct Patient<'a> {
    client: Client,
    model: &'a str,
    /// The output cap a session sends for this model, if any.
    max_tokens: Option<u32>,
    report: Report,
}

impl Patient<'_> {
    async fn ask(
        &mut self,
        messages: &[Message],
        tools: &[Value],
        max_tokens: u32,
        effort: Effort,
    ) -> Result<Completion, String> {
        let turn = Request::turn(self.model, messages, tools, Some(max_tokens), None);
        self.report.requests += 1;
        let done = self.client.complete(Request { effort, ..turn }).await.map_err(|e| format!("{e:#}"))?;
        self.report.prompt_tokens += done.usage.prompt_tokens;
        self.report.completion_tokens += done.usage.completion_tokens;
        Ok(done)
    }
}

/// Probe `model` through `client`, handing each finding to `found` as it is
/// reached. `max_tokens` is the cap a session would send.
pub async fn run(client: &Client, model: &str, max_tokens: Option<u32>, mut found: impl FnMut(&Finding)) -> Report {
    let mut client = client.clone();
    // The question is what the server does with reasoning, so it must be sent
    // whatever this config says about sending it.
    client.provider.reasoning = Reasoning::Echo;
    client.provider.reasoning_max_bytes = None;
    let mut p = Patient { client, model, max_tokens, report: Report::default() };
    let mut tell = |p: &mut Patient<'_>, f: Finding| {
        found(&f);
        p.report.findings.push(f);
    };
    let first = match probes::reply(&mut p).await {
        Ok((first, f)) => {
            tell(&mut p, f);
            first
        }
        Err(f) => {
            // Nothing else can be learned from a server that does not answer.
            tell(&mut p, f);
            return p.report;
        }
    };
    let f = probes::thinking_switch(&mut p, &first).await;
    tell(&mut p, f);
    for f in probes::template(&mut p, &first).await {
        tell(&mut p, f);
    }
    let f = calls::parallel(&mut p).await;
    tell(&mut p, f);
    let f = calls::arguments(&mut p).await;
    tell(&mut p, f);
    let f = calls::types(&mut p).await;
    tell(&mut p, f);
    let f = probes::cut_off(&mut p).await;
    tell(&mut p, f);
    let f = probes::cache(&mut p).await;
    tell(&mut p, f);
    p.report
}
