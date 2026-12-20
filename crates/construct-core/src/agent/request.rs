//! What the main loop asks the model for: the request body as sent, with the
//! reasoning effort this session's turns use (`/effort`, ADR 0082) and the
//! images of recent tool results for a model that sees them (ADR 0085). The
//! effort is journaled with the model as a `model` row, so resume and the TUI
//! read it back from the journal.

use super::{Agent, Event, Events};
use crate::config::Effort;
use crate::event::payload::{self, ModelSwitch};
use crate::llm::{self, Message};
use serde_json::Value;

pub(super) fn sent_max_tokens(body: &[u8]) -> Option<u64> {
    serde_json::from_slice::<Value>(body).ok()?.get("max_tokens")?.as_u64()
}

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

    /// The journal event for the serialized request body.
    pub(super) fn request_event(&self, body: &[u8], defs: &[Value]) -> Event {
        Event::Request(payload::Request {
            model: self.cfg.model.clone(),
            bytes: body.len() as u64,
            n_tools: defs.len() as u64,
            tools: defs.iter().filter_map(|d| d["function"]["name"].as_str().map(String::from)).collect(),
            max_tokens: sent_max_tokens(body),
        })
    }

    /// The request body for `messages` with these tools, as sent, its images
    /// as placeholders (`Blobs::inline` fills them in). Whether the model sees
    /// images is read from its catalog here, before every request, and given
    /// to the tools, so the calls this request asks for know after a switch.
    pub(super) fn body(&self, messages: &[Message], defs: &[Value]) -> Vec<u8> {
        let images = self.cfg.sees_images();
        self.ctx.set_sees_images(images);
        let model = self.cfg.wire_id(&self.cfg.model);
        let messages = self.blobs.present(messages);
        let turn = llm::Request::turn(&model, &messages, defs, self.cfg.max_tokens, self.cfg.temperature);
        self.client.body(&llm::Request { effort: self.effort, images, ..turn })
    }

    /// What the images `messages` sends cost, in estimated tokens.
    pub(super) fn image_tokens(&self, messages: &[Message]) -> u64 {
        llm::image::tokens(messages, self.cfg.sees_images())
    }
}

#[cfg(test)]
mod tests {
    use super::sent_max_tokens;

    #[test]
    fn request_cap_is_read_from_the_serialized_body() {
        assert_eq!(sent_max_tokens(br#"{"max_tokens":8192}"#), Some(8192));
        assert_eq!(sent_max_tokens(br#"{"messages":[]}"#), None);
    }
}
