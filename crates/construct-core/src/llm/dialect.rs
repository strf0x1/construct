//! What one endpoint needs beyond the plain OpenAI request body.
//!
//! The design choice: the client builds one standard body, and a `Provider`
//! then edits that JSON for its dialect. Every provider quirk lives here as a
//! field on `Provider` and a few lines in `shape`, never as a branch in the
//! client, the agent or the learning pass. The plain `openai` dialect leaves
//! the body untouched, so local and unknown servers see only standard fields.
//! Responses need no dialect: `usage::Usage::parse` reads every provider's
//! fields.

use super::message::{DETAILS, REASONING_KEYS, ephemeral};
use super::{Message, Request};
use crate::config::{CacheMode, Dialect, Effort, ProviderConfig, Reasoning};
use crate::endpoint::Endpoint;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Where a request marks its cache breakpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Breakpoint {
    None,
    /// A top-level `cache_control`: the provider puts it on the last
    /// cacheable block, so every request extends the cached prefix
    /// (OpenRouter's automatic caching for Anthropic).
    Request,
    /// `cache_control` on the newest system or user content part. Gemini
    /// behind OpenRouter honours only the last breakpoint, and documents it
    /// on those roles.
    LastPrompt,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Provider {
    /// Resolved: never `Dialect::Auto`.
    pub dialect: Dialect,
    pub cache: CacheMode,
    pub reasoning: Reasoning,
    /// The effort a request gets when it names none (`[provider] reasoning_effort`).
    pub effort: Effort,
    pub template_thinking: bool,
    pub reasoning_max_bytes: Option<usize>,
    pub top_p: Option<f32>,
    pub min_p: Option<f32>,
    pub presence_penalty: Option<f32>,
    pub stream_usage: bool,
    pub prompt_cache_key: Option<String>,
    pub extra_body: BTreeMap<String, Value>,
}

impl Provider {
    pub fn new(cfg: &ProviderConfig, base_url: &str) -> Self {
        Self {
            dialect: cfg.resolve_dialect(base_url),
            cache: cfg.cache,
            reasoning: cfg.reasoning,
            effort: cfg.reasoning_effort,
            template_thinking: cfg.template_thinking,
            reasoning_max_bytes: cfg.reasoning_max_bytes,
            top_p: cfg.top_p,
            min_p: cfg.min_p,
            presence_penalty: cfg.presence_penalty,
            stream_usage: cfg.stream_usage.unwrap_or(true),
            prompt_cache_key: cfg.prompt_cache_key.unwrap_or(false).then(synth_cache_key),
            extra_body: cfg.extra_body.clone(),
        }
    }

    /// The dialect `ep` speaks.
    pub fn of(ep: &Endpoint) -> Self {
        Self::new(ep.provider_config(), &ep.base_url)
    }

    pub fn name(&self) -> &'static str {
        match self.dialect {
            Dialect::OpenRouter => "openrouter",
            Dialect::OpenAi | Dialect::Auto => "openai",
        }
    }

    /// Which breakpoint a request for `model` carries. Model ids are
    /// OpenRouter's `vendor/name`.
    pub fn breakpoint(&self, model: &str) -> Breakpoint {
        if self.cache == CacheMode::Off || self.dialect != Dialect::OpenRouter {
            return Breakpoint::None;
        }
        match model.split_once('/').map(|(vendor, _)| vendor) {
            Some("anthropic") => Breakpoint::Request,
            Some("google") => Breakpoint::LastPrompt,
            _ => Breakpoint::None,
        }
    }

    /// Adjust a standard body for this provider. `effort` is the request's
    /// own; `Effort::Default` falls back to the provider's.
    pub fn shape(&self, model: &str, effort: Effort, body: &mut Value) {
        match self.reasoning {
            Reasoning::Drop => drop_reasoning(body, None),
            Reasoning::CurrentTurn => drop_prior_turn_reasoning(body),
            Reasoning::Echo => {}
        }
        if let Some(cap) = self.reasoning_max_bytes {
            cap_reasoning(body, cap);
        }
        if !self.stream_usage
            && let Some(obj) = body.as_object_mut()
        {
            obj.remove("stream_options");
        }
        if let Some(v) = self.top_p {
            body["top_p"] = json!(v);
        }
        if let Some(v) = self.min_p {
            body["min_p"] = json!(v);
        }
        if let Some(v) = self.presence_penalty {
            body["presence_penalty"] = json!(v);
        }
        if let Some(key) = &self.prompt_cache_key {
            body["prompt_cache_key"] = json!(key);
        }
        if let Some(obj) = body.as_object_mut() {
            for (k, v) in &self.extra_body {
                if !matches!(k.as_str(), "model" | "messages" | "stream") {
                    obj.insert(k.clone(), v.clone());
                }
            }
        }
        self.set_effort(if effort.is_default() { self.effort } else { effort }, body);
        match self.breakpoint(model) {
            Breakpoint::None => {
                shape_part_marks(body, false);
            }
            Breakpoint::Request => body["cache_control"] = ephemeral(),
            Breakpoint::LastPrompt => {
                // A strategy that marked a part knows where its prefix ends;
                // only that one breakpoint survives.
                if !shape_part_marks(body, true) {
                    mark_last_prompt(body);
                }
            }
        }
    }

    /// Ask for `effort` the way this provider understands it (ADR 0082):
    /// OpenRouter's `reasoning` object, else the standard `reasoning_effort`.
    /// A template switch says on or off; "none" then needs nothing else, since
    /// some servers reject `reasoning_effort: "none"`.
    fn set_effort(&self, effort: Effort, body: &mut Value) {
        let level = match effort {
            Effort::Default => return,
            Effort::None => "none",
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
        };
        if self.dialect == Dialect::OpenRouter {
            body["reasoning"] = json!({ "effort": level });
            return;
        }
        if self.template_thinking {
            body["chat_template_kwargs"] = json!({ "enable_thinking": effort != Effort::None });
            if effort == Effort::None {
                return;
            }
        }
        body["reasoning_effort"] = json!(level);
    }
}

/// The fields `set_effort` sends: a 400 naming one is an [`EffortRejected`].
const EFFORT_PARAMS: [&str; 3] = ["reasoning_effort", "chat_template_kwargs", "enable_thinking"];

/// A 400 that names a reasoning-effort field, so a caller with a fallback
/// can retry without one (ADR 0082). Displays as the plain 400 did.
#[derive(Debug)]
pub struct EffortRejected(pub String);

impl std::fmt::Display for EffortRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EffortRejected {}

impl EffortRejected {
    /// `Some` when a 400's body names a field `set_effort` sends.
    pub fn of(status: u16, body: &str, message: String) -> Option<Self> {
        (status == 400 && EFFORT_PARAMS.iter().any(|p| body.contains(p))).then_some(Self(message))
    }
}

fn synth_cache_key() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("construct-{}-{n}", std::process::id())
}

/// The body every OpenAI-compatible endpoint accepts.
pub(super) fn standard_body(req: &Request<'_>) -> Value {
    let mut body = json!({
        "model": req.model,
        "messages": req.messages.iter().map(Message::wire).collect::<Vec<_>>(),
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    if !req.tools.is_empty() {
        body["tools"] = json!(req.tools);
    }
    if let Some(m) = req.max_tokens {
        body["max_tokens"] = json!(m);
    }
    if let Some(t) = req.temperature {
        body["temperature"] = json!(t);
    }
    body
}

/// Remove echoed reasoning fields from assistant messages before `upto` (all
/// messages when `None`).
fn drop_reasoning(body: &mut Value, upto: Option<usize>) {
    let Some(msgs) = body["messages"].as_array_mut() else { return };
    let limit = upto.unwrap_or(msgs.len()).min(msgs.len());
    for m in msgs.iter_mut().take(limit).filter_map(Value::as_object_mut) {
        for key in REASONING_KEYS.iter().chain([&DETAILS]) {
            m.remove(*key);
        }
    }
}

/// Strip reasoning from assistant messages before the latest real `user`
/// message (ignoring harness `<system-reminder>` nudges), preserving reasoning
/// within the active turn's tool-call loop.
fn drop_prior_turn_reasoning(body: &mut Value) {
    let Some(msgs) = body["messages"].as_array() else { return };
    let Some(last_user) = msgs.iter().rposition(|m| {
        m["role"].as_str() == Some("user") && !m["content"].as_str().is_some_and(|c| c.starts_with("<system-reminder>"))
    }) else {
        return;
    };
    drop_reasoning(body, Some(last_user));
}

/// Omit any assistant reasoning text exceeding `cap` bytes so runaway thinking
/// from an earlier hop does not inflate context or induce length imitation.
fn cap_reasoning(body: &mut Value, cap: usize) {
    let Some(msgs) = body["messages"].as_array_mut() else { return };
    for m in msgs.iter_mut().filter_map(Value::as_object_mut) {
        for key in REASONING_KEYS {
            if m.get(key).and_then(Value::as_str).is_some_and(|s| s.len() > cap) {
                m.remove(key);
            }
        }
    }
}

/// Remove the `cache_control` of every marked content part, keeping only the
/// last marked one when `keep_last`. Returns whether the body had any.
/// Move a fork's Anthropic breakpoint off the top level and onto the last
/// message before the appended instruction. A top-level `cache_control` sits
/// after that instruction, so the fork writes the whole prefix instead of
/// reading it; a breakpoint on the pre-instruction message reads it.
pub(crate) fn fork_breakpoint(body: &mut Value) {
    let Some(obj) = body.as_object_mut() else { return };
    obj.remove("cache_control");
    let Some(msgs) = obj.get_mut("messages").and_then(Value::as_array_mut) else { return };
    // The instruction is last. The breakpoint belongs on the message just
    // before it — a tool result can carry one as a text content part, and that
    // is the token boundary the previous turn's top-level breakpoint cached.
    let Some(prev) = msgs.iter_mut().rev().nth(1) else { return };
    match prev.get_mut("content") {
        Some(Value::String(text)) => {
            let text = std::mem::take(text);
            prev["content"] = json!([{ "type": "text", "text": text, "cache_control": ephemeral() }]);
        }
        Some(Value::Array(parts)) => {
            if let Some(last) = parts.last_mut()
                && last.get("cache_control").is_none()
            {
                last["cache_control"] = ephemeral();
            }
        }
        _ => {}
    }
}

fn shape_part_marks(body: &mut Value, keep_last: bool) -> bool {
    let Some(msgs) = body["messages"].as_array_mut() else { return false };
    let mut marks = Vec::new();
    for m in msgs.iter_mut() {
        let Some(parts) = m.get_mut("content").and_then(Value::as_array_mut) else { continue };
        for part in parts.iter_mut() {
            if part.get("cache_control").is_some() {
                marks.push(part);
            }
        }
    }
    let n = marks.len();
    for (i, part) in marks.into_iter().enumerate() {
        let remove = !keep_last || i + 1 != n;
        if remove && let Some(obj) = part.as_object_mut() {
            obj.remove("cache_control");
        }
    }
    n > 0
}

/// Turn the newest system/user message's text into one content part that
/// carries the breakpoint.
fn mark_last_prompt(body: &mut Value) {
    let Some(msgs) = body["messages"].as_array_mut() else { return };
    let last = msgs.iter_mut().rev().find(|m| matches!(m["role"].as_str(), Some("system" | "user")));
    if let Some(m) = last
        && let Some(text) = m["content"].as_str().filter(|t| !t.is_empty())
    {
        m["content"] = json!([{ "type": "text", "text": text, "cache_control": ephemeral() }]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(dialect: Dialect, cache: CacheMode, url: &str) -> Provider {
        Provider::new(&ProviderConfig { dialect, cache, ..ProviderConfig::default() }, url)
    }

    fn body() -> Value {
        json!({ "model": "m", "messages": [
            { "role": "system", "content": "sys" },
            { "role": "user", "content": "hi" },
            { "role": "assistant", "content": null, "tool_calls": [] },
            { "role": "tool", "content": "out", "tool_call_id": "1" },
        ]})
    }

    #[test]
    fn auto_dialect_follows_the_host() {
        let auto = |u| provider(Dialect::Auto, CacheMode::Auto, u).dialect;
        assert_eq!(auto("https://openrouter.ai/api/v1"), Dialect::OpenRouter);
        assert_eq!(auto("http://127.0.0.1:8080/v1"), Dialect::OpenAi);
        assert_eq!(auto("https://evil.example/openrouter.ai/v1"), Dialect::OpenAi);
        assert_eq!(
            provider(Dialect::OpenRouter, CacheMode::Auto, "http://127.0.0.1:1/v1").dialect,
            Dialect::OpenRouter
        );
    }

    #[test]
    fn plain_openai_body_is_untouched() {
        let mut b = body();
        provider(Dialect::OpenAi, CacheMode::Auto, "http://localhost/v1").shape(
            "anthropic/claude",
            Effort::Default,
            &mut b,
        );
        assert_eq!(b, body());
    }

    #[test]
    fn anthropic_gets_a_request_breakpoint_and_gemini_the_last_prompt() {
        let or = provider(Dialect::OpenRouter, CacheMode::Auto, "");
        let mut b = body();
        or.shape("anthropic/claude-haiku-5.5", Effort::Default, &mut b);
        assert_eq!(b["cache_control"], ephemeral());
        assert_eq!(b["messages"], body()["messages"]);

        let mut b = body();
        or.shape("google/gemini-3-flash", Effort::Default, &mut b);
        assert!(b.get("cache_control").is_none());
        assert_eq!(b["messages"][1]["content"][0]["cache_control"], ephemeral());
        assert_eq!(b["messages"][1]["content"][0]["text"], "hi");
        assert_eq!(b["messages"][0]["content"], "sys");

        let mut b = body();
        or.shape("deepseek/deepseek-v4.1-flash", Effort::Default, &mut b);
        assert!(b.get("cache_control").is_none() && b["messages"] == body()["messages"]);
    }

    #[test]
    fn cache_off_marks_nothing() {
        let off = provider(Dialect::OpenRouter, CacheMode::Off, "");
        assert_eq!(off.breakpoint("anthropic/claude"), Breakpoint::None);
        assert_eq!(off.breakpoint("google/gemini"), Breakpoint::None);
    }

    /// Two marked parts in different messages, so a single-breakpoint
    /// provider has something to remove.
    fn marked() -> Value {
        json!({ "model": "m", "messages": [
            { "role": "system", "content": [
                { "type": "text", "text": "sys", "cache_control": ephemeral() },
            ]},
            { "role": "user", "content": [
                { "type": "text", "text": "a" },
                { "type": "text", "text": "b", "cache_control": ephemeral() },
            ]},
            { "role": "tool", "content": "out", "tool_call_id": "1" },
        ]})
    }

    /// The same messages with every part mark removed.
    fn unmarked() -> Value {
        json!({ "model": "m", "messages": [
            { "role": "system", "content": [{ "type": "text", "text": "sys" }] },
            { "role": "user", "content": [{ "type": "text", "text": "a" }, { "type": "text", "text": "b" }] },
            { "role": "tool", "content": "out", "tool_call_id": "1" },
        ]})
    }

    fn marks(v: &Value) -> usize {
        match v {
            Value::Object(o) => {
                o.keys().filter(|k| *k == "cache_control").count() + o.values().map(marks).sum::<usize>()
            }
            Value::Array(a) => a.iter().map(marks).sum(),
            _ => 0,
        }
    }

    #[test]
    fn a_plain_endpoint_never_sees_a_part_mark() {
        let mut b = marked();
        provider(Dialect::OpenAi, CacheMode::Auto, "http://localhost/v1").shape(
            "anthropic/claude",
            Effort::Default,
            &mut b,
        );
        assert_eq!(marks(&b), 0);
        assert_eq!(b, unmarked());
    }

    #[test]
    fn request_keeps_part_marks_and_adds_the_top_level_one() {
        let mut b = marked();
        provider(Dialect::OpenRouter, CacheMode::Auto, "").shape("anthropic/claude-haiku-5.5", Effort::Default, &mut b);
        assert_eq!(b["cache_control"], ephemeral());
        assert_eq!(b["messages"], marked()["messages"]);
    }

    #[test]
    fn last_prompt_keeps_only_the_last_part_mark() {
        let mut b = marked();
        provider(Dialect::OpenRouter, CacheMode::Auto, "").shape("google/gemini-3-flash", Effort::Default, &mut b);
        assert!(b.get("cache_control").is_none());
        assert_eq!(marks(&b), 1);
        assert_eq!(b["messages"][1]["content"][1]["cache_control"], ephemeral());
        let mut expected = marked();
        expected["messages"][0]["content"][0].as_object_mut().unwrap().remove("cache_control");
        assert_eq!(b, expected);
    }

    #[test]
    fn deepseek_gets_no_part_mark() {
        let mut b = marked();
        provider(Dialect::OpenRouter, CacheMode::Auto, "").shape(
            "deepseek/deepseek-v4.1-flash",
            Effort::Default,
            &mut b,
        );
        assert!(b.get("cache_control").is_none());
        assert_eq!(marks(&b), 0);
    }

    /// The effort fields `shape` writes for `effort` on a provider.
    fn effort(p: &Provider, effort: Effort) -> Value {
        let mut b = json!({ "model": "m", "messages": [] });
        p.shape("m", effort, &mut b);
        if let Some(o) = b.as_object_mut() {
            o.retain(|k, _| ["reasoning", "reasoning_effort", "chat_template_kwargs"].contains(&k.as_str()));
        }
        b
    }

    #[test]
    fn effort_takes_each_dialects_field_and_default_sends_nothing() {
        let plain = provider(Dialect::OpenAi, CacheMode::Auto, "http://localhost/v1");
        assert_eq!(effort(&plain, Effort::Default), json!({}));
        assert_eq!(effort(&plain, Effort::None), json!({ "reasoning_effort": "none" }));
        assert_eq!(effort(&plain, Effort::High), json!({ "reasoning_effort": "high" }));
        let or = provider(Dialect::OpenRouter, CacheMode::Auto, "");
        assert_eq!(effort(&or, Effort::Low), json!({ "reasoning": { "effort": "low" } }));
        let template = Provider { template_thinking: true, ..plain };
        assert_eq!(effort(&template, Effort::None), json!({ "chat_template_kwargs": { "enable_thinking": false } }));
        assert_eq!(
            effort(&template, Effort::Medium),
            json!({ "chat_template_kwargs": { "enable_thinking": true }, "reasoning_effort": "medium" })
        );
    }

    #[test]
    fn a_request_without_an_effort_takes_the_providers() {
        let p = Provider { effort: Effort::High, ..provider(Dialect::OpenAi, CacheMode::Auto, "http://localhost/v1") };
        assert_eq!(effort(&p, Effort::Default), json!({ "reasoning_effort": "high" }));
        assert_eq!(effort(&p, Effort::None), json!({ "reasoning_effort": "none" }), "the request's own wins");
    }

    #[test]
    fn only_a_400_naming_an_effort_field_is_an_effort_rejection() {
        let of = |status, body| EffortRejected::of(status, body, "msg".into()).is_some();
        assert!(of(400, "Unrecognized request argument supplied: reasoning_effort"));
        assert!(of(400, r#"{"error":"chat_template_kwargs must be an object"}"#));
        assert!(!of(400, "max_tokens is too large"));
        assert!(!of(500, "reasoning_effort"));
    }

    #[test]
    fn reasoning_drop_strips_every_echoed_field() {
        let cfg = ProviderConfig { reasoning: Reasoning::Drop, ..ProviderConfig::default() };
        let mut b = json!({ "messages": [
            { "role": "assistant", "content": "a", "reasoning_content": "r", "reasoning": "r", "reasoning_details": [] },
        ]});
        Provider::new(&cfg, "http://localhost/v1").shape("m", Effort::Default, &mut b);
        assert_eq!(b["messages"][0], json!({ "role": "assistant", "content": "a" }));
    }

    #[test]
    fn current_turn_reasoning_strips_prior_turns_and_keeps_active_turn() {
        let cfg = ProviderConfig { reasoning: Reasoning::CurrentTurn, ..ProviderConfig::default() };
        let mut b = json!({ "messages": [
            { "role": "user", "content": "turn 1" },
            { "role": "assistant", "content": "a1", "reasoning_content": "old thought" },
            { "role": "user", "content": "turn 2" },
            { "role": "assistant", "content": null, "reasoning_content": "current thought", "tool_calls": [] },
            { "role": "tool", "content": "out", "tool_call_id": "1" },
        ]});
        Provider::new(&cfg, "http://localhost/v1").shape("m", Effort::Default, &mut b);
        assert!(b["messages"][1].get("reasoning_content").is_none());
        assert_eq!(b["messages"][3]["reasoning_content"], "current thought");
    }

    #[test]
    fn local_wire_knobs_and_reasoning_cap_shape_the_body() {
        let mut extra = BTreeMap::new();
        extra.insert("chat_template_kwargs".into(), json!({ "enable_thinking": false }));
        extra.insert("model".into(), json!("cannot-override"));
        let cfg = ProviderConfig {
            reasoning_max_bytes: Some(10),
            reasoning_effort: Effort::Low,
            top_p: Some(0.9),
            min_p: Some(0.05),
            presence_penalty: Some(0.2),
            stream_usage: Some(false),
            prompt_cache_key: Some(true),
            extra_body: extra,
            ..ProviderConfig::default()
        };
        let mut b = json!({
            "model": "qwen",
            "stream": true,
            "stream_options": { "include_usage": true },
            "messages": [
                { "role": "assistant", "content": "a", "reasoning_content": "short" },
                { "role": "assistant", "content": "b", "reasoning_content": "this reasoning exceeds ten bytes" },
            ]
        });
        Provider::new(&cfg, "http://localhost:8000/v1").shape("qwen", Effort::Default, &mut b);
        assert_eq!(b["model"], "qwen", "extra_body never overwrites core fields");
        assert!(b.get("stream_options").is_none());
        assert_eq!(b["reasoning_effort"], "low");
        assert_eq!(b["chat_template_kwargs"], json!({ "enable_thinking": false }));
        assert!(b["prompt_cache_key"].as_str().is_some_and(|k| k.starts_with("construct-")));
        assert_eq!(b["messages"][0]["reasoning_content"], "short");
        assert!(b["messages"][1].get("reasoning_content").is_none());
    }

    #[test]
    fn a_fork_moves_the_breakpoint_before_the_instruction() {
        let mut b = json!({
            "cache_control": { "type": "ephemeral" },
            "messages": [
                { "role": "system", "content": "sys" },
                { "role": "user", "content": "the conversation" },
                { "role": "user", "content": "Summarize the conversation above." }
            ]
        });
        fork_breakpoint(&mut b);
        assert!(b.get("cache_control").is_none(), "the top-level breakpoint is gone");
        assert_eq!(b["messages"][1]["content"][0]["cache_control"], ephemeral());
        assert_eq!(b["messages"][1]["content"][0]["text"], "the conversation");
        assert!(b["messages"][2]["content"].is_string(), "the instruction stays plain");

        let mut parts = json!({
            "messages": [
                { "role": "user", "content": [ { "type": "text", "text": "a" } ] },
                { "role": "user", "content": "instruction" }
            ]
        });
        fork_breakpoint(&mut parts);
        assert_eq!(parts["messages"][0]["content"][0]["cache_control"], ephemeral());
    }
}
