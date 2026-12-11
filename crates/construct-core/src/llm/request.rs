//! What one model call asks for, before a dialect shapes it into a body:
//! the model, the conversation, the tools offered and the call's knobs.

use super::{Effort, Message};
use serde_json::Value;

pub struct Request<'a> {
    pub model: &'a str,
    pub messages: &'a [Message],
    pub tools: &'a [Value],
    pub max_tokens: Option<u32>,
    pub temperature: Option<f32>,
    /// `Effort::Default` takes the provider's (`[provider] reasoning_effort`).
    pub effort: Effort,
    /// Whether the model sees images: tool results' images go on the wire.
    pub images: bool,
}

impl<'a> Request<'a> {
    /// A main-loop call: tools offered, and the provider's own effort.
    pub fn turn(
        model: &'a str,
        messages: &'a [Message],
        tools: &'a [Value],
        max_tokens: Option<u32>,
        temperature: Option<f32>,
    ) -> Self {
        Self { model, messages, tools, max_tokens, temperature, effort: Effort::Default, images: false }
    }
}
