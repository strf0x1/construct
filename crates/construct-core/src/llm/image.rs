//! Images in the conversation: a tool result names them by reference
//! ([`ImageRef`]), and the wire shows them to a model that sees images.
//!
//! The one choice to know: a tool message stays text on the wire, because
//! most providers take only text there. A run of tool messages that carries
//! images is followed by one `user` message holding them, built here and
//! never stored: the journal keeps the reference on the tool message, so
//! nothing that reads history mistakes it for the user speaking. The parts'
//! URLs are [`SCHEME`] placeholders the agent swaps for `data:` URLs just
//! before sending (`crate::blobs`), so every size the harness measures stays
//! free of base64 (ADR 0085).

use super::Message;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The URL prefix of a placeholder: `construct-blob:<mime>;<sha256>`.
pub const SCHEME: &str = "construct-blob:";

/// Rounds an image rides along for. Older ones leave the wire, so a long
/// session does not pay for every screenshot it ever took; the tool's text
/// stays, and reading the file again attaches it again.
pub const KEEP_ROUNDS: usize = 3;

/// The longest edge most providers scale an image down to before counting it.
const LONG_EDGE: f64 = 1568.0;
/// Pixels per image token: 28×28 patches (Qwen-VL), about Claude's 750.
const PIXELS_PER_TOKEN: f64 = 784.0;
/// What an image of unknown size is assumed to cost.
const UNKNOWN_TOKENS: u64 = 1024;

/// One image a tool result carries, stored in the project's blob store.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ImageRef {
    /// Hex SHA-256 of the bytes: the blob's name.
    pub blob: String,
    pub mime: String,
    /// What the model is told the image is (the path a tool read).
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
}

impl ImageRef {
    /// The placeholder URL the agent swaps for the bytes.
    pub fn url(&self) -> String {
        format!("{SCHEME}{};{}", self.mime, self.blob)
    }

    /// Roughly what a provider counts for it, scaled to its long edge.
    pub fn tokens(&self) -> u64 {
        let (Some(w), Some(h)) = (self.width, self.height) else { return UNKNOWN_TOKENS };
        let (w, h) = (f64::from(w.max(1)), f64::from(h.max(1)));
        let scale = (LONG_EDGE / w.max(h)).min(1.0);
        ((w * scale * h * scale / PIXELS_PER_TOKEN).ceil() as u64).max(1)
    }
}

/// Index of the first message whose images still ride along: the start of
/// the last [`KEEP_ROUNDS`] rounds (a round starts at an assistant message).
fn fresh_from(msgs: &[Message]) -> usize {
    let starts: Vec<usize> = msgs.iter().enumerate().filter(|(_, m)| m.role == "assistant").map(|(i, _)| i).collect();
    starts.len().checked_sub(KEEP_ROUNDS).and_then(|i| starts.get(i)).copied().unwrap_or(0)
}

/// The images the wire carries for `msgs`, by message index.
fn attached(msgs: &[Message], on: bool) -> impl Iterator<Item = (usize, &ImageRef)> {
    let from = if on { fresh_from(msgs) } else { msgs.len() };
    msgs.iter().enumerate().skip(from).flat_map(|(i, m)| m.images.iter().map(move |r| (i, r)))
}

/// What the images `msgs` sends cost, in tokens; zero when `on` is false.
pub fn tokens(msgs: &[Message], on: bool) -> u64 {
    attached(msgs, on).map(|(_, r)| r.tokens()).sum()
}

/// `msgs` on the wire: each as [`Message::wire`], a user message's own images
/// join its content, and after each run of tool messages with images, a user
/// message showing them.
pub(super) fn wire_messages(msgs: &[Message], on: bool) -> Vec<Value> {
    let mut by_index: Vec<Vec<&ImageRef>> = vec![vec![]; msgs.len()];
    for (i, r) in attached(msgs, on) {
        by_index[i].push(r);
    }
    let mut out = Vec::with_capacity(msgs.len() + 1);
    let mut pending: Vec<&ImageRef> = vec![];
    for (i, m) in msgs.iter().enumerate() {
        let mut w = m.wire();
        if m.role == "user" && !by_index[i].is_empty() {
            with_images(&mut w, &by_index[i]);
        }
        out.push(w);
        pending.extend(by_index[i].iter().copied());
        let run_ends = msgs.get(i + 1).is_none_or(|next| next.role != "tool");
        if m.role == "tool" && run_ends && !pending.is_empty() {
            out.push(showing(&std::mem::take(&mut pending)));
        }
    }
    out
}

/// A picture a prompt carried, as an image part on the wire.
fn image_part(r: &ImageRef) -> Value {
    json!({ "type": "image_url", "image_url": { "url": r.url() } })
}

/// Put a user message's images on its wire content: the text it already has,
/// then each picture. A content array (parts) keeps its own parts and gains
/// the images at the end; a bare string becomes a text part plus the images.
fn with_images(w: &mut Value, images: &[&ImageRef]) {
    let extra: Vec<Value> = images.iter().map(|r| image_part(r)).collect();
    match std::mem::take(&mut w["content"]) {
        Value::String(s) => {
            let mut parts = vec![];
            if !s.is_empty() {
                parts.push(json!({ "type": "text", "text": s }));
            }
            parts.extend(extra);
            w["content"] = json!(parts);
        }
        Value::Array(mut parts) => {
            parts.extend(extra);
            w["content"] = json!(parts);
        }
        other => {
            let mut parts: Vec<Value> = other.as_array().cloned().unwrap_or_default();
            parts.extend(extra);
            w["content"] = json!(parts);
        }
    }
}

fn showing(images: &[&ImageRef]) -> Value {
    let mut parts = vec![json!({ "type": "text", "text": "Images from the tool results above:" })];
    for r in images {
        parts.push(json!({ "type": "text", "text": r.name }));
        parts.push(json!({ "type": "image_url", "image_url": { "url": r.url() } }));
    }
    json!({ "role": "user", "content": parts })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(name: &str) -> ImageRef {
        ImageRef {
            blob: "ab".repeat(32),
            mime: "image/png".into(),
            name: name.into(),
            width: Some(56),
            height: Some(28),
        }
    }

    fn tool(id: &str, images: Vec<ImageRef>) -> Message {
        Message { images, ..Message::tool(id, "result") }
    }

    fn turn(images: Vec<Vec<ImageRef>>) -> Vec<Message> {
        let mut msgs = vec![Message::system("s"), Message::user("u"), Message::text("assistant", "")];
        for (i, imgs) in images.into_iter().enumerate() {
            msgs.push(tool(&format!("c{i}"), imgs));
        }
        msgs
    }

    #[test]
    fn a_run_of_tool_results_is_followed_by_one_message_with_its_images() {
        let msgs = turn(vec![vec![img("a.png")], vec![], vec![img("b.png")]]);
        let wire = wire_messages(&msgs, true);
        assert_eq!(wire.len(), msgs.len() + 1);
        assert_eq!(wire[3]["role"], "tool", "tool results stay text and stay together");
        assert_eq!(wire[5]["role"], "tool");
        let shown = &wire[6];
        assert_eq!(shown["role"], "user");
        let urls: Vec<&str> =
            shown["content"].as_array().unwrap().iter().filter_map(|p| p["image_url"]["url"].as_str()).collect();
        assert_eq!(urls.len(), 2);
        assert!(urls[0].starts_with("construct-blob:image/png;abab"), "{}", urls[0]);
        assert!(shown["content"].as_array().unwrap().iter().any(|p| p["text"] == "b.png"));
    }

    #[test]
    fn a_model_that_sees_no_images_gets_none() {
        let msgs = turn(vec![vec![img("a.png")]]);
        assert_eq!(wire_messages(&msgs, false).len(), msgs.len());
        assert_eq!(tokens(&msgs, false), 0);
        assert_eq!(tokens(&msgs, true), 2, "56×28 is two 28-pixel patches");
    }

    #[test]
    fn images_leave_the_wire_after_their_rounds() {
        let mut msgs = turn(vec![vec![img("old.png")]]);
        for i in 0..KEEP_ROUNDS {
            msgs.push(Message::text("assistant", ""));
            msgs.push(tool(&format!("n{i}"), vec![]));
        }
        assert_eq!(wire_messages(&msgs, true).len(), msgs.len(), "old.png is {} rounds back", KEEP_ROUNDS + 1);
        msgs.pop();
        msgs.pop();
        assert_eq!(wire_messages(&msgs, true).len(), msgs.len() + 1, "and rode along until then");
    }

    #[test]
    fn a_big_image_is_counted_at_the_size_a_provider_scales_it_to() {
        let r = ImageRef { width: Some(3136), height: Some(1568), ..img("big.png") };
        assert_eq!(r.tokens(), (1568 * 784 / 784) as u64);
        assert_eq!(ImageRef { width: None, ..img("x") }.tokens(), UNKNOWN_TOKENS);
    }

    #[test]
    fn a_message_without_images_serializes_as_before() {
        let v = serde_json::to_value(Message::tool("c", "x")).unwrap();
        assert!(v.get("images").is_none());
    }
}
