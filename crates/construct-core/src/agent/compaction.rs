//! The agent's side of fitting: ask the context strategy to cut, and turn its
//! answer into the event or note a run already emitted.
//!
//! The one choice a reader must know: only an overflow makes a failed cut an
//! `Error`. Otherwise the prompt still fits, the turn goes on uncut, and the
//! failure is a `Note` (ADR 0025), so a run that recovered does not fail.

use super::{Agent, Event, Events};
use crate::compact::{self, Reason};
use crate::config::{Config, Effort};
use crate::context::{Complete, Env, Fit};
use crate::journal::notes::Kind;
use crate::llm::{self, Message, Usage};
use serde_json::Value;
use std::sync::Mutex;

/// The summarizer failed and there was nothing to stub, below the window.
const SUMMARY_FAILED: Kind = Kind { class: "compaction", name: "summary_failed", cap: 20 };

impl Agent {
    /// The prompt budget: the window as known now, less the output reserve.
    pub(super) fn budget(&self) -> u64 {
        compact::budget(self.cfg_context_window(), self.cfg.max_tokens)
    }

    /// Let the strategy cut history if it says so. Returns whether anything
    /// was cut.
    pub(super) async fn compact(&mut self, defs: &[Value], reason: Reason, tx: &Events) -> bool {
        let window = self.cfg_context_window();
        let budget = self.budget();
        let ratio = self.bytes_per_token;
        let (client, model, max_tokens, temperature) =
            (self.client.clone(), self.cfg.wire_id(&self.cfg.model), self.cfg.max_tokens, self.cfg.temperature);
        let images = self.cfg.sees_images();
        let size = move |messages: &[Message]| {
            let req = llm::Request::turn(&model, messages, defs, max_tokens, temperature);
            (client.body(&req).len() as f64 / ratio) as u64 + llm::image::tokens(messages, images)
        };
        let llm = Llm {
            client: &self.client,
            cfg: &self.cfg,
            blobs: &self.blobs,
            rejected: Mutex::new(None),
            effort: self.effort,
        };
        let warm = reason != Reason::Overflow
            && self.last_request_at.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(240));
        let fit = {
            let env = Env {
                size: &size,
                budget,
                window,
                bytes_per_token: ratio,
                cfg: &self.cfg,
                llm: &llm,
                tools: defs,
                warm,
            };
            self.context.fit(&env, reason).await
        };
        if let Some(detail) = llm.rejected.into_inner().ok().flatten() {
            self.notes.record(llm::notes::PARAM_REJECTED, &detail);
            self.notes.flush(&self.journal, tx);
        }
        match fit {
            Fit::Changed(event) => {
                self.journal.emit(*event, tx);
                self.last_prompt_tokens = 0;
                self.prefix.note_compaction();
                true
            }
            Fit::Unchanged => false,
            Fit::NothingToCut => {
                if reason == Reason::Overflow {
                    self.journal
                        .emit(Event::Error { message: "the prompt is too long and nothing is left to cut".into() }, tx);
                }
                false
            }
            Fit::Failed(detail) => {
                if reason == Reason::Overflow {
                    self.journal.emit(Event::Error { message: format!("compaction failed: {detail}") }, tx);
                } else {
                    self.notes.record(SUMMARY_FAILED, &detail);
                    self.notes.flush(&self.journal, tx);
                }
                false
            }
        }
    }
}

/// The strategy's one model call, priced from the catalog like any request.
/// It asks for `[compaction] reasoning_effort`; a provider that rejects the
/// field gets the call again without it, and `rejected` says so (ADR 0082).
struct Llm<'a> {
    client: &'a llm::Client,
    cfg: &'a Config,
    blobs: &'a crate::blobs::Blobs,
    rejected: Mutex<Option<String>>,
    /// The run's own effort: on explicit-cache APIs a fork sends it so the
    /// cache key matches; on `template_thinking` servers it uses compaction's
    /// effort (thinking off appends after the cached prefix).
    effort: Effort,
}

#[async_trait::async_trait]
impl Complete for Llm<'_> {
    async fn complete(
        &self,
        model: &str,
        messages: Vec<Message>,
        max_tokens: Option<u32>,
    ) -> (Result<llm::Completion, String>, Usage) {
        self.send(model, messages, &[], max_tokens, false).await
    }

    async fn complete_fork(
        &self,
        model: &str,
        messages: Vec<Message>,
        tools: &[Value],
        max_tokens: Option<u32>,
    ) -> (Result<llm::Completion, String>, Usage) {
        self.send(model, messages, tools, max_tokens, true).await
    }
}

impl Llm<'_> {
    async fn send(
        &self,
        model: &str,
        messages: Vec<Message>,
        tools: &[Value],
        max_tokens: Option<u32>,
        fork: bool,
    ) -> (Result<llm::Completion, String>, Usage) {
        let selector = if model.is_empty() { &self.cfg.model } else { model };
        let (client, wire) = match self.client.for_model(self.cfg, selector) {
            Ok(v) => v,
            Err(e) => return (Err(format!("{e:#}")), Usage::default()),
        };
        // A fork must send the live turn's own effort: toggling thinking or
        // chat_template_kwargs changes the provider's cache key (measured 0%
        // hit on both Anthropic/OpenRouter and local oMLX Qwen4).
        let mut effort = if fork { self.effort } else { self.cfg.compaction.reasoning_effort };
        let images = fork && self.cfg.sees_images();
        let presented =
            if images { self.blobs.present(&messages) } else { std::borrow::Cow::Borrowed(messages.as_slice()) };
        loop {
            let req = llm::Request {
                model: &wire,
                messages: &presented,
                tools,
                max_tokens,
                temperature: None,
                effort,
                images,
            };
            let result = if fork {
                let body = self.blobs.inline(client.body_fork(&req));
                client.stream_body(body, None, &mut llm::notes::Discard).await.map(|mut c| {
                    c.message.restore_markup();
                    c
                })
            } else {
                client.complete(req).await
            };
            match result {
                Ok(mut c) => {
                    super::limits::price(self.cfg, selector, &mut c.usage);
                    let usage = c.usage.clone();
                    return (Ok(c), usage);
                }
                Err(e) if !effort.is_default() && e.downcast_ref::<llm::EffortRejected>().is_some() => {
                    #[expect(clippy::unwrap_used, reason = "poisoned lock: a panic already failed the turn")]
                    let mut rejected = self.rejected.lock().unwrap();
                    *rejected =
                        Some(format!("compaction reasoning_effort: {}", crate::text::truncate(&format!("{e:#}"), 200)));
                    effort = Effort::Default;
                }
                Err(e) => return (Err(format!("{e:#}")), Usage::default()),
            }
        }
    }
}
