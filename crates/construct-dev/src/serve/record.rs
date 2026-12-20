//! What the recording proxy writes about each request.
//!
//! The design choice: the log keeps only hashes of tool-call arguments, so a
//! bench can spot a re-read after compaction without recording argument values.

use serde_json::{Value, json};

/// The fields a bench reads back from one request, including signatures of
/// the calls the harness echoed in its last assistant message.
pub(super) fn summarize(body: &Value) -> Value {
    let tools: Vec<String> = body["tools"]
        .as_array()
        .map(|t| {
            t.iter().filter_map(|x| x.pointer("/function/name").and_then(Value::as_str).map(String::from)).collect()
        })
        .unwrap_or_default();
    let msgs = body["messages"].as_array().cloned().unwrap_or_default();
    let system_chars: usize = msgs
        .iter()
        .filter(|m| m["role"] == "system")
        .map(|m| match &m["content"] {
            Value::String(s) => s.len(),
            other => other.to_string().len(),
        })
        .sum();
    json!({
        "model": body["model"],
        "max_tokens": body["max_tokens"],
        "stream": body["stream"],
        "n_messages": msgs.len(),
        "last_role": msgs.last().map(|m| m["role"].clone()).unwrap_or(Value::Null),
        "n_tools": tools.len(),
        "tools": tools,
        "system_chars": system_chars,
        "tools_chars": body["tools"].to_string().len(),
        "prev_calls": prev_calls(&msgs),
    })
}

/// `name:hash` of each tool call in the request's last assistant message,
/// the reply before this request. Every harness echoes its calls back, so
/// the bench can see a call repeated after compaction without logging any
/// arguments (bench/wire_compaction.py). The hash is std's SipHash with fixed
/// keys: stable within one build, which is all a run needs.
fn prev_calls(msgs: &[Value]) -> Vec<String> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let Some(last) = msgs.iter().rev().find(|m| m["role"] == "assistant") else { return vec![] };
    let Some(calls) = last["tool_calls"].as_array() else { return vec![] };
    calls
        .iter()
        .map(|c| {
            let name = c.pointer("/function/name").and_then(Value::as_str).unwrap_or("");
            let args = match c.pointer("/function/arguments") {
                Some(Value::String(s)) => s.clone(),
                Some(v) => v.to_string(),
                None => String::new(),
            };
            let mut h = DefaultHasher::new();
            args.hash(&mut h);
            format!("{name}:{:016x}", h.finish())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prev_calls_signs_the_last_assistant_messages_calls() {
        let call = |name: &str, args: &str| json!({ "id": "x", "type": "function", "function": { "name": name, "arguments": args } });
        let body = json!({ "messages": [
            { "role": "user", "content": "go" },
            { "role": "assistant", "tool_calls": [call("bash", "{}")] },
            { "role": "tool", "content": "ok" },
            { "role": "assistant", "tool_calls": [call("read", r#"{"path":"a.rs"}"#), call("read", r#"{"path":"b.rs"}"#)] },
            { "role": "tool", "content": "a" },
            { "role": "tool", "content": "b" },
        ] });
        let sigs: Vec<String> = serde_json::from_value(summarize(&body)["prev_calls"].clone()).unwrap();
        assert_eq!(sigs.len(), 2, "only the last assistant message: {sigs:?}");
        assert!(sigs.iter().all(|s| s.starts_with("read:")));
        assert_ne!(sigs[0], sigs[1], "different arguments, different signatures");
        let again =
            json!({ "messages": [{ "role": "assistant", "tool_calls": [call("read", r#"{"path":"a.rs"}"#)] }] });
        assert_eq!(summarize(&again)["prev_calls"][0], json!(sigs[0]), "the same call signs the same");
        assert_eq!(summarize(&json!({ "messages": [] }))["prev_calls"], json!([]));
    }

    #[test]
    fn summarize_records_the_output_cap_sent() {
        assert_eq!(summarize(&json!({ "max_tokens": 8192 }))["max_tokens"], json!(8192));
        assert_eq!(summarize(&json!({}))["max_tokens"], json!(null));
    }
}
