//! What the main loop asks the model for: the request body as sent, with the
//! reasoning effort this session's turns use (`/effort`, ADR 0082). The
//! effort is journaled with the model as a `model` row, so resume and the TUI
//! read it back from the journal.

use super::{Agent, Event, Events};
use crate::config::Effort;
use crate::event::payload::ModelSwitch;
use crate::llm::{self, Message};
use serde_json::Value;

impl Agent {
    /// Ask for `effort` from the next request on; `Effort::Default` goes back
    /// to the provider's `reasoning_effort`. Summaries keep their own.
    pub fn set_effort(&mut self, effort: Effort, tx: &Events) {
        self.effort = effort;
        self.journal.emit(self.model_switch(), tx);
    }

    /// The `model` row for what the next turns go to.
    pub(super) fn model_switch(&self) -> Event {
        Event::Model(ModelSwitch {
            model: self.cfg.model.clone(),
            provider: self.cfg.provider_name(),
            context_window: self.cfg.context_window,
            max_tokens: self.cfg.max_tokens,
            effort: self.effort,
        })
    }

    /// The request body for `messages` with these tools, as sent.
    pub(super) fn body(&self, messages: &[Message], defs: &[Value]) -> Vec<u8> {
        let model = self.cfg.wire_id(&self.cfg.model);
        let turn = llm::Request::turn(&model, messages, defs, self.cfg.max_tokens, self.cfg.temperature);
        self.client.body(&llm::Request { effort: self.effort, ..turn })
    }
}
