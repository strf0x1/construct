//! Folding a chat-completions SSE stream into one `Completion`: text and
//! reasoning deltas forwarded as they arrive, tool-call fragments joined by
//! index, reasoning kept with the key it came under (and OpenRouter's
//! `reasoning_details` merged block by block) so it can be sent back, and the
//! usage from whichever chunk carries it. Framing works on
//! bytes and decodes whole lines only, so a chunk boundary inside a
//! multibyte character never reaches the decoder.

mod calls;

use super::loop_detect::{self, Detector};
use super::message::{DETAILS, REASONING_KEYS};
use super::notes::{self, Notes};
use super::think::ThinkGate;
use super::{Completion, Delta, Message, THINKING_LOOP, Usage};
use crate::text::truncate;
use anyhow::{Result, anyhow, bail};
use calls::CallSlots;
use serde_json::Value;
use tokio::sync::mpsc;

/// Read the final wire body, since request overrides and rejected fields
/// removed on retry can change whether the template opens a thought.
pub(super) fn thinking_disabled(body: &[u8]) -> bool {
    let Ok(body) = serde_json::from_slice::<Value>(body) else { return false };
    let effort_is_off = |key| matches!(body.pointer(key).and_then(Value::as_str), Some("none" | "off" | "disabled"));
    body.pointer("/chat_template_kwargs/enable_thinking").and_then(Value::as_bool) == Some(false)
        || effort_is_off("/chat_template_kwargs/reasoning_effort")
        || effort_is_off("/reasoning_effort")
        || effort_is_off("/reasoning/effort")
}

/// SSE framing: bytes in, the payload of each complete `data:` line out.
#[derive(Default)]
pub(super) struct Sse {
    buf: Vec<u8>,
}

impl Sse {
    pub(super) fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(chunk);
        let mut out = vec![];
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            if let Some(data) = line.trim_end_matches(['\r', '\n']).strip_prefix("data:") {
                out.push(data.trim_start().to_string());
            }
        }
        out
    }

    /// EOF completes the last data line even if the provider omitted its LF.
    pub(super) fn finish(&mut self) -> Option<String> {
        self.push(b"\n").into_iter().next()
    }
}

/// The string fields of a `reasoning_details` block that stream in pieces.
const DETAIL_TEXT: [&str; 3] = ["text", "summary", "data"];

#[derive(Default)]
pub(super) struct Accumulator {
    content: String,
    refusal: String,
    reasoning: String,
    reasoning_field: Option<&'static str>,
    details: Vec<Value>,
    think: ThinkGate,
    calls: CallSlots,
    saw_tool_call: bool,
    choice_error: Option<String>,
    usage: Usage,
    finish: String,
    model: Option<String>,
    loop_detect: Detector,
    thinking_loop: Option<loop_detect::Match>,
}

impl Accumulator {
    pub(super) fn new(prefilled_think: bool) -> Self {
        Self { think: ThinkGate::new(prefilled_think), ..Self::default() }
    }

    /// One `data:` payload. True at `[DONE]`; an `error` object ends the stream.
    pub(super) fn data(
        &mut self,
        data: &str,
        tx: Option<&mpsc::UnboundedSender<Delta>>,
        notes: &mut dyn Notes,
    ) -> Result<bool> {
        if data == "[DONE]" {
            // A clean end without a finish reason is still complete; only a
            // stream that ends with neither is truncated (#47, #484).
            if self.finish.is_empty() {
                self.finish = "stop".into();
            }
            return Ok(true);
        }
        if data.is_empty() {
            return Ok(false);
        }
        let v: Value = match serde_json::from_str(data) {
            Ok(v) => v,
            Err(e) => {
                notes.record(notes::BAD_CHUNK, &format!("{e}: {}", truncate(data, 80)));
                return Ok(false);
            }
        };
        if let Some(err) = v.get("error") {
            bail!("model endpoint error: {}", truncate(&err.to_string(), 600));
        }
        self.feed(&v, tx, notes);
        Ok(self.thinking_loop.is_some())
    }

    fn watch_reasoning(&mut self, text: &str) {
        if self.thinking_loop.is_none()
            && let Some(m) = self.loop_detect.push(text)
        {
            self.thinking_loop = Some(m);
            self.finish = THINKING_LOOP.into();
        }
    }

    pub(super) fn feed(&mut self, v: &Value, tx: Option<&mpsc::UnboundedSender<Delta>>, notes: &mut dyn Notes) {
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            self.usage = Usage::parse(u);
        }
        if let Some(m) = v.get("model").and_then(Value::as_str).filter(|m| !m.is_empty()) {
            self.model = Some(m.to_string());
        }
        let Some(choice) = v.get("choices").and_then(|c| c.get(0)) else { return };
        if let Some(err) = choice.get("error").filter(|e| !e.is_null()) {
            self.choice_error = Some(truncate(&err.to_string(), 600));
        }
        if let Some(f) = choice.get("finish_reason").and_then(Value::as_str) {
            self.finish = f.to_string();
        }
        let Some(d) = choice.get("delta") else { return };
        if let Some(r) = d.get("refusal").and_then(Value::as_str).filter(|r| !r.is_empty()) {
            self.loop_detect.reset();
            self.refusal.push_str(r);
            if self.content.is_empty()
                && let Some(tx) = tx
            {
                let _ = tx.send(Delta::Text(r.to_string()));
            }
        }
        let mut saw_protocol_reasoning = false;
        for key in REASONING_KEYS {
            if let Some(t) = d.get(key).and_then(Value::as_str) {
                saw_protocol_reasoning = true;
                self.think.lock_protocol(&mut self.content, &mut self.reasoning, tx);
                if !t.is_empty() {
                    self.reasoning_field.get_or_insert(key);
                    self.reasoning.push_str(t);
                    self.watch_reasoning(t);
                    if let Some(tx) = tx {
                        let _ = tx.send(Delta::Reasoning(t.to_string()));
                    }
                }
                break;
            }
        }
        if let Some(blocks) = d.get(DETAILS).and_then(Value::as_array) {
            if !blocks.is_empty() && !saw_protocol_reasoning {
                self.think.lock_protocol(&mut self.content, &mut self.reasoning, tx);
            }
            for b in blocks {
                // A details-only stream carries the thought here: forward its
                // text so the thinking indicator behaves as with
                // `reasoning_content` (#522). The echo back stays the
                // structured blocks, so `reasoning` itself is not filled.
                if self.reasoning_field.is_none() && !saw_protocol_reasoning {
                    let mut sent = false;
                    for key in ["text", "summary"] {
                        if let Some(t) = b.get(key).and_then(Value::as_str)
                            && !t.is_empty()
                        {
                            self.watch_reasoning(t);
                            if !sent {
                                sent = true;
                                if let Some(tx) = tx {
                                    let _ = tx.send(Delta::Reasoning(t.to_string()));
                                }
                            }
                        }
                    }
                }
                self.detail(b);
            }
        }
        if let Some(t) = d.get("content").and_then(Value::as_str).filter(|t| !t.is_empty()) {
            let (before_c, before_r) = (self.content.len(), self.reasoning.len());
            self.think.push_content(t, &mut self.content, &mut self.reasoning, tx);
            if self.content.len() > before_c {
                self.loop_detect.reset();
            }
            if self.reasoning.len() > before_r
                && let Some(new_r) = self.reasoning.get(before_r..).map(str::to_string)
            {
                self.watch_reasoning(&new_r);
            }
        }
        if let Some(calls) = d.get("tool_calls").and_then(Value::as_array) {
            if !calls.is_empty() {
                self.loop_detect.reset();
                self.saw_tool_call = true;
            }
            self.calls.feed(calls, tx, notes);
        }
    }

    pub(super) fn has_output(&self) -> bool {
        !self.content.is_empty()
            || !self.refusal.is_empty()
            || !self.reasoning.is_empty()
            || !self.details.is_empty()
            || self.saw_tool_call
    }

    /// Fold one streamed `reasoning_details` piece: a piece of the block
    /// before it (same type and index) extends its text, anything else starts
    /// a block. The provider wants the sequence back unchanged.
    fn detail(&mut self, b: &Value) {
        let Some(piece) = b.as_object() else { return };
        let same = |prev: &Value| {
            let id = piece.get("id").filter(|v| !v.is_null());
            prev.get("type") == piece.get("type")
                && prev.get("index") == piece.get("index")
                && (id.is_none() || prev.get("id").filter(|v| !v.is_null()).is_none() || prev.get("id") == id)
        };
        let Some(prev) = self.details.last_mut().filter(|p| same(p)).and_then(Value::as_object_mut) else {
            self.details.push(b.clone());
            return;
        };
        for (k, v) in piece {
            // A null (a signature not yet known) never erases a value.
            if v.is_null() {
                prev.entry(k.clone()).or_insert(Value::Null);
                continue;
            }
            match (prev.get_mut(k), v.as_str()) {
                (Some(Value::String(acc)), Some(more)) if DETAIL_TEXT.contains(&k.as_str()) => acc.push_str(more),
                _ => {
                    prev.insert(k.clone(), v.clone());
                }
            }
        }
    }

    pub(super) fn finished(&self) -> bool {
        !self.finish.is_empty()
    }

    pub(super) fn finish(mut self) -> Result<Completion> {
        self.think.finish(&mut self.content, &mut self.reasoning);
        if self.finish == "error" || self.choice_error.is_some() {
            return Err(anyhow!(
                "model stream error: {}",
                self.choice_error.unwrap_or_else(|| r#"provider returned finish_reason "error""#.into())
            ));
        }
        let tool_calls = self.calls.finish();
        if self.content.is_empty()
            && self.refusal.is_empty()
            && tool_calls.is_empty()
            && self.reasoning.is_empty()
            && self.details.is_empty()
            && self.finish.is_empty()
        {
            return Err(anyhow!("model returned an empty stream"));
        }
        let looped = self.thinking_loop.is_some();
        Ok(Completion {
            message: Message {
                role: "assistant".into(),
                content: (!self.content.is_empty())
                    .then_some(self.content)
                    .or_else(|| (!self.refusal.is_empty()).then_some(self.refusal)),
                parts: vec![],
                tool_calls: if looped { vec![] } else { tool_calls },
                tool_call_id: None,
                // Keep `reasoning` for journal/diagnostics, but clear the echo
                // keys on a loop so the poisoned repetition is never sent back (#452).
                reasoning_field: (!looped && !self.reasoning.is_empty())
                    .then_some(self.reasoning_field)
                    .flatten()
                    .map(String::from),
                reasoning: if self.reasoning.is_empty() { None } else { Some(self.reasoning) },
                reasoning_details: (!looped && !self.details.is_empty()).then_some(Value::Array(self.details)),
                images: vec![],
            },
            usage: Usage { served: self.model, ..self.usage },
            finish_reason: if looped { THINKING_LOOP.into() } else { self.finish },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::prop;
    use proptest::prelude::*;
    use serde_json::json;

    /// One line of a stream as a provider might send it.
    fn line() -> impl Strategy<Value = String> {
        let delta = |d: Value| json!({ "choices": [{ "delta": d }] }).to_string();
        prop_oneof![
            4 => prop::text().prop_map(move |t| delta(json!({ "content": t }))),
            2 => prop::text().prop_map(move |t| delta(json!({ "reasoning_content": t }))),
            3 => (0u64..3, proptest::option::of("[a-z_]{1,8}"), prop::text()).prop_map(move |(i, name, args)| {
                delta(json!({ "tool_calls": [{ "index": i, "id": format!("c{i}"), "function": { "name": name, "arguments": args } }] }))
            }),
            1 => Just(json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }], "usage": { "prompt_tokens": 3 } }).to_string()),
            1 => proptest::sample::select(&["not json {", "", "[DONE"][..]).prop_map(String::from),
        ]
        .prop_map(|d| format!("data: {d}"))
    }

    /// The stream's bytes: lines ended by LF or CRLF, comments and blank
    /// lines between them, then `[DONE]`.
    fn stream() -> impl Strategy<Value = Vec<u8>> {
        let framed =
            (prop_oneof![3 => line(), 1 => Just(": keep-alive".to_string()), 1 => Just(String::new())], any::<bool>())
                .prop_map(|(l, crlf)| format!("{l}{}", if crlf { "\r\n" } else { "\n" }));
        (proptest::collection::vec(framed, 0..24), any::<bool>())
            .prop_map(|(ls, lf)| format!("{}data: [DONE]{}", ls.concat(), if lf { "\n" } else { "" }).into_bytes())
    }

    fn fold<'a>(chunks: impl Iterator<Item = &'a [u8]>) -> (Option<(Message, String)>, bool) {
        let (mut sse, mut acc, mut notes) =
            (Sse::default(), Accumulator::default(), crate::journal::notes::Coalescer::default());
        for chunk in chunks {
            for data in sse.push(chunk) {
                if acc.data(&data, None, &mut notes).unwrap() {
                    return (acc.finish().ok().map(|c| (c.message, c.finish_reason)), true);
                }
            }
        }
        let done = sse.finish().is_some_and(|data| acc.data(&data, None, &mut notes).unwrap());
        (acc.finish().ok().map(|c| (c.message, c.finish_reason)), done)
    }

    proptest! {
        #![proptest_config(prop::config())]

        /// However the network cuts the bytes (inside a CRLF, inside a
        /// four-byte emoji), the stream folds to the same completion.
        #[test]
        fn a_stream_split_anywhere_folds_like_the_whole(bytes in stream(), cuts in proptest::collection::vec(any::<prop::Index>(), 0..12)) {
            let mut at: Vec<usize> = cuts.iter().map(|c| c.index(bytes.len() + 1)).collect();
            at.push(0);
            at.push(bytes.len());
            at.sort_unstable();
            let whole = fold(std::iter::once(&bytes[..]));
            let split = fold(at.windows(2).map(|w| &bytes[w[0]..w[1]]));
            prop_assert!(whole.1, "the [DONE] line always ends the stream");
            prop_assert_eq!(whole, split);
        }
    }

    #[test]
    fn eof_flushes_a_fragmented_unicode_data_line_once() {
        let mut sse = Sse::default();
        let data = r#"{"choices":[{"delta":{"content":"last 🌱"},"finish_reason":"stop"}]}"#;
        for byte in format!("data: {data}").as_bytes() {
            assert!(sse.push(&[*byte]).is_empty());
        }
        assert_eq!(sse.finish().as_deref(), Some(data));
        assert_eq!(sse.finish(), None);
    }

    #[test]
    fn eof_does_not_repeat_terminated_lines_or_emit_comments() {
        for tail in ["", ": keep-alive", "event: message"] {
            let mut sse = Sse::default();
            assert_eq!(sse.push(b"data: first\r\n"), ["first"]);
            assert!(sse.push(tail.as_bytes()).is_empty());
            assert_eq!(sse.finish(), None);
        }
    }

    #[test]
    fn the_completion_names_the_model_the_stream_said_served_it() {
        let (mut acc, mut notes) = (Accumulator::default(), crate::journal::notes::Coalescer::default());
        acc.feed(
            &json!({ "model": "vendor/real-model", "choices": [{ "delta": { "content": "hi" } }] }),
            None,
            &mut notes,
        );
        acc.feed(
            &json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }], "usage": { "prompt_tokens": 3 } }),
            None,
            &mut notes,
        );
        let c = acc.finish().unwrap();
        assert_eq!((c.usage.served.as_deref(), c.usage.prompt_tokens), (Some("vendor/real-model"), 3));
    }

    fn call(id: &str, args: &str) -> Value {
        json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "id": id, "function": { "name": "read", "arguments": args } }] } }] })
    }

    #[test]
    fn a_new_id_at_a_used_index_is_noted_and_the_same_id_is_not() {
        let mut acc = Accumulator::default();
        let mut notes = crate::journal::notes::Coalescer::default();
        acc.feed(&call("a", "{"), None, &mut notes);
        acc.feed(&call("a", "}"), None, &mut notes);
        assert!(notes.drain().is_empty(), "a repeated id is the stream continuing");
        acc.feed(&call("b", "{}"), None, &mut notes);
        match notes.drain().as_slice() {
            [crate::event::Event::Note { kind, detail, count: 1, .. }] => {
                assert_eq!(kind, "index_collision");
                assert!(detail.contains("a then b"), "{detail}");
            }
            other => panic!("{other:?}"),
        }
    }

    fn delta(d: Value) -> Value {
        json!({ "choices": [{ "delta": d }] })
    }

    #[test]
    fn reasoning_remembers_the_key_it_came_in() {
        let mut acc = Accumulator::default();
        let mut notes = crate::journal::notes::Coalescer::default();
        acc.feed(&delta(json!({ "reasoning": "think" })), None, &mut notes);
        acc.feed(&delta(json!({ "reasoning": "ing" })), None, &mut notes);
        let m = acc.finish().unwrap().message;
        assert_eq!((m.reasoning.as_deref(), m.reasoning_field.as_deref()), (Some("thinking"), Some("reasoning")));
    }

    #[test]
    fn reasoning_details_pieces_join_into_blocks_in_order() {
        let mut acc = Accumulator::default();
        let mut notes = crate::journal::notes::Coalescer::default();
        let text = |t: &str, sig: Value| json!({ "type": "reasoning.text", "text": t, "signature": sig, "id": "r1", "format": "anthropic-claude-v1", "index": 0 });
        acc.feed(&delta(json!({ DETAILS: [text("Let me ", Value::Null)] })), None, &mut notes);
        acc.feed(&delta(json!({ DETAILS: [text("look.", Value::Null)] })), None, &mut notes);
        acc.feed(&delta(json!({ DETAILS: [text("", json!("sig=="))] })), None, &mut notes);
        acc.feed(
            &delta(json!({ DETAILS: [{ "type": "reasoning.encrypted", "data": "xyz", "index": 1 }] })),
            None,
            &mut notes,
        );
        let m = acc.finish().unwrap().message;
        assert_eq!(
            m.reasoning_details,
            Some(json!([
                { "type": "reasoning.text", "text": "Let me look.", "signature": "sig==", "id": "r1", "format": "anthropic-claude-v1", "index": 0 },
                { "type": "reasoning.encrypted", "data": "xyz", "index": 1 },
            ]))
        );
        assert!(m.reasoning.is_none(), "details alone are not plain reasoning");
    }

    #[test]
    fn details_only_streaming_forwards_the_thought_as_a_reasoning_delta() {
        let mut acc = Accumulator::default();
        let mut notes = crate::journal::notes::Coalescer::default();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let text = |t: &str| json!({ "type": "reasoning.text", "text": t, "index": 0 });
        acc.feed(&delta(json!({ DETAILS: [text("Let me ")] })), Some(&tx), &mut notes);
        acc.feed(&delta(json!({ DETAILS: [text("look.")] })), Some(&tx), &mut notes);
        // A summary-only block forwards too, once per block.
        acc.feed(
            &delta(json!({ DETAILS: [{ "type": "reasoning.summary", "summary": "checked.", "index": 0 }] })),
            Some(&tx),
            &mut notes,
        );
        assert!(matches!(rx.try_recv(), Ok(Delta::Reasoning(t)) if t == "Let me "));
        assert!(matches!(rx.try_recv(), Ok(Delta::Reasoning(t)) if t == "look."));
        assert!(matches!(rx.try_recv(), Ok(Delta::Reasoning(t)) if t == "checked."));
        assert!(rx.try_recv().is_err());
        let m = acc.finish().unwrap().message;
        assert!(m.reasoning.is_none(), "the echo back stays the structured blocks");
        assert!(m.reasoning_details.is_some());

        // Once a protocol key carries the thought, details do not echo it again.
        let mut acc = Accumulator::default();
        let (tx, mut rx) = mpsc::unbounded_channel();
        acc.feed(&delta(json!({ "reasoning": "plan" })), Some(&tx), &mut notes);
        acc.feed(&delta(json!({ DETAILS: [text("plan again")] })), Some(&tx), &mut notes);
        assert!(matches!(rx.try_recv(), Ok(Delta::Reasoning(t)) if t == "plan"));
        assert!(rx.try_recv().is_err(), "details must not duplicate protocol reasoning");
    }

    #[test]
    fn a_thought_signature_stays_with_its_call() {
        let mut acc = Accumulator::default();
        let mut notes = crate::journal::notes::Coalescer::default();
        let sig = json!({ "google": { "thought_signature": "c2ln" } });
        let first =
            json!({ "index": 0, "id": "a", "function": { "name": "read", "arguments": "{}" }, "extra_content": sig });
        let second = json!({ "index": 1, "id": "b", "function": { "name": "read", "arguments": "{}" } });
        acc.feed(&delta(json!({ "tool_calls": [first, second] })), None, &mut notes);
        let calls = acc.finish().unwrap().message.tool_calls;
        assert_eq!(calls[0].extra_content, Some(sig), "parallel calls: only the first is signed");
        assert_eq!(calls[1].extra_content, None);
    }

    #[test]
    fn a_repeating_reasoning_stream_stops_early_and_suppresses_echo() {
        let mut acc = Accumulator::default();
        let mut notes = crate::journal::notes::Coalescer::default();
        let chunk = delta(json!({ "reasoning_content": "Wait, no. " })).to_string();
        let mut stopped = false;
        for _ in 0..30 {
            if acc.data(&chunk, None, &mut notes).unwrap() {
                stopped = true;
                break;
            }
        }
        assert!(stopped, "accumulator must stop mid-stream on a reasoning cycle");
        assert!(acc.finished());
        let c = acc.finish().unwrap();
        assert_eq!(c.finish_reason, THINKING_LOOP);
        assert!(c.message.reasoning.as_deref().is_some_and(|r| r.contains("Wait, no. ")));
        assert_eq!(c.message.reasoning_field, None, "looping reasoning must not be echoed back");
        assert_eq!(c.message.reasoning_details, None);
        assert!(c.message.tool_calls.is_empty());
    }

    #[test]
    fn index_collision_keeps_both_calls_intact() {
        let mut acc = Accumulator::default();
        let mut notes = crate::journal::notes::Coalescer::default();
        acc.feed(&call("a", r#"{"path":"one.rs"}"#), None, &mut notes);
        acc.feed(&call("b", r#"{"path":"two.rs"}"#), None, &mut notes);
        let calls = acc.finish().unwrap().message.tool_calls;
        assert_eq!(calls.len(), 2);
        assert_eq!((calls[0].id.as_str(), calls[0].function.arguments.as_str()), ("a", r#"{"path":"one.rs"}"#));
        assert_eq!((calls[1].id.as_str(), calls[1].function.arguments.as_str()), ("b", r#"{"path":"two.rs"}"#));
    }

    #[test]
    fn missing_index_groups_by_id_and_accepts_object_arguments() {
        let mut acc = Accumulator::default();
        let mut notes = crate::journal::notes::Coalescer::default();
        acc.feed(
            &delta(json!({ "tool_calls": [{ "id": "x1", "function": { "name": "read", "arguments": { "path": "a.rs" } } }] })),
            None,
            &mut notes,
        );
        acc.feed(
            &delta(
                json!({ "tool_calls": [{ "id": "x2", "function": { "name": "read", "arguments": "{\"path\":" } }] }),
            ),
            None,
            &mut notes,
        );
        acc.feed(&delta(json!({ "tool_calls": [{ "function": { "arguments": "\"b.rs\"}" } }] })), None, &mut notes);
        let calls = acc.finish().unwrap().message.tool_calls;
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].function.arguments, r#"{"path":"a.rs"}"#);
        assert_eq!(calls[1].function.arguments, r#"{"path":"b.rs"}"#);
    }

    #[test]
    fn finish_reason_error_is_an_error_even_without_top_level_error() {
        let mut acc = Accumulator::default();
        let mut notes = crate::journal::notes::Coalescer::default();
        acc.feed(&json!({ "choices": [{ "delta": {}, "finish_reason": "error" }] }), None, &mut notes);
        let err = acc.finish().unwrap_err().to_string();
        assert!(err.contains("error"), "{err}");
    }

    #[test]
    fn choice_error_message_is_carried_in_finish_error() {
        let mut acc = Accumulator::default();
        let mut notes = crate::journal::notes::Coalescer::default();
        acc.feed(
            &json!({ "choices": [{ "delta": {}, "finish_reason": "error", "error": { "message": "upstream overloaded" } }] }),
            None,
            &mut notes,
        );
        assert!(acc.finish().unwrap_err().to_string().contains("upstream overloaded"));
    }

    #[test]
    fn refusal_deltas_become_the_message_and_stream_as_text() {
        let mut acc = Accumulator::default();
        let mut notes = crate::journal::notes::Coalescer::default();
        let (tx, mut rx) = mpsc::unbounded_channel();
        acc.feed(&delta(json!({ "refusal": "I cannot " })), Some(&tx), &mut notes);
        acc.feed(&delta(json!({ "refusal": "comply." })), Some(&tx), &mut notes);
        acc.feed(&json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }] }), Some(&tx), &mut notes);
        assert!(matches!(rx.try_recv(), Ok(Delta::Text(t)) if t == "I cannot "));
        assert!(matches!(rx.try_recv(), Ok(Delta::Text(t)) if t == "comply."));
        let c = acc.finish().unwrap();
        assert_eq!(c.message.content.as_deref(), Some("I cannot comply."));
    }

    #[test]
    fn raw_think_tags_split_without_setting_reasoning_field() {
        let mut acc = Accumulator::default();
        let mut notes = crate::journal::notes::Coalescer::default();
        acc.feed(&delta(json!({ "content": "<th" })), None, &mut notes);
        acc.feed(&delta(json!({ "content": "ink>plan</th" })), None, &mut notes);
        acc.feed(&delta(json!({ "content": "ink>\nanswer" })), None, &mut notes);
        let m = acc.finish().unwrap().message;
        assert_eq!(m.reasoning.as_deref(), Some("plan"));
        assert_eq!(m.reasoning_field, None, "raw tags must not invent a wire reasoning field");
        assert_eq!(m.content.as_deref(), Some("answer"));
    }

    #[test]
    fn prefilled_think_routes_leading_chunks_before_the_closer() {
        for opening in [&[][..], &["<th", "ink>"][..]] {
            let mut acc = Accumulator::new(true);
            let mut notes = crate::journal::notes::Coalescer::default();
            let (tx, mut rx) = mpsc::unbounded_channel();
            for chunk in opening {
                acc.feed(&delta(json!({ "content": chunk })), Some(&tx), &mut notes);
            }
            acc.feed(&delta(json!({ "content": "plan" })), Some(&tx), &mut notes);
            assert!(matches!(rx.try_recv(), Ok(Delta::Reasoning(text)) if text == "plan"));
            assert!(rx.try_recv().is_err());

            acc.feed(&delta(json!({ "content": "</th" })), Some(&tx), &mut notes);
            assert!(rx.try_recv().is_err());
            acc.feed(&delta(json!({ "content": "ink>answer" })), Some(&tx), &mut notes);
            assert!(matches!(rx.try_recv(), Ok(Delta::Text(text)) if text == "answer"));
            let message = acc.finish().unwrap().message;
            assert_eq!(message.reasoning.as_deref(), Some("plan"));
            assert_eq!(message.content.as_deref(), Some("answer"));
            assert_eq!(message.reasoning_field, None);
        }
    }

    #[test]
    fn structured_reasoning_disables_inline_think_splitting() {
        for prefilled_think in [false, true] {
            let mut acc = Accumulator::new(prefilled_think);
            let mut notes = crate::journal::notes::Coalescer::default();
            acc.feed(&delta(json!({ "reasoning_content": "real plan" })), None, &mut notes);
            acc.feed(&delta(json!({ "content": "literal <think>tag</think> in docs" })), None, &mut notes);
            let m = acc.finish().unwrap().message;
            assert_eq!(m.reasoning.as_deref(), Some("real plan"));
            assert_eq!(m.reasoning_field.as_deref(), Some("reasoning_content"));
            assert_eq!(m.content.as_deref(), Some("literal <think>tag</think> in docs"));
        }
    }
}
