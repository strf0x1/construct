//! Breakpoint placement for a compaction fork request: on an Anthropic route,
//! move `cache_control` off the top level and onto the message immediately
//! before the appended summarization instruction so the fork reads the live
//! prefix from cache instead of writing it again.

use super::{Client, Request, dialect, message::ephemeral};
use serde_json::{Value, json};

impl Client {
    /// A compaction fork's body: identical to [`Client::body`] except that an
    /// Anthropic-route cache breakpoint moves to the message right before the
    /// appended summarization instruction so the fork reads the live prefix
    /// from cache instead of writing it again.
    pub fn body_fork(&self, req: &Request<'_>) -> Vec<u8> {
        let mut body = dialect::standard_body(req);
        self.provider.shape(req.model, req.effort, &mut body);
        self.learned.apply(&mut body);
        if matches!(self.provider.breakpoint(req.model), dialect::Breakpoint::Request) {
            move_breakpoint(&mut body);
        }
        serde_json::to_vec(&body).unwrap_or_default()
    }
}

/// Move a fork's Anthropic breakpoint off the top level and onto the last
/// message before the appended instruction.
fn move_breakpoint(body: &mut Value) {
    let Some(obj) = body.as_object_mut() else { return };
    obj.remove("cache_control");
    let Some(msgs) = obj.get_mut("messages").and_then(Value::as_array_mut) else { return };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_top_level_breakpoint_onto_pre_instruction_message() {
        let mut b = json!({
            "cache_control": { "type": "ephemeral" },
            "messages": [
                { "role": "system", "content": "sys" },
                { "role": "tool", "content": "result", "tool_call_id": "c1" },
                { "role": "user", "content": "Summarize the conversation above." }
            ]
        });
        move_breakpoint(&mut b);
        assert!(b.get("cache_control").is_none());
        assert_eq!(b["messages"][1]["content"][0]["cache_control"], ephemeral());
        assert_eq!(b["messages"][1]["content"][0]["text"], "result");
        assert!(b["messages"][2]["content"].is_string());

        let mut parts = json!({
            "messages": [
                { "role": "user", "content": [ { "type": "text", "text": "a" } ] },
                { "role": "user", "content": "instruction" }
            ]
        });
        move_breakpoint(&mut parts);
        assert_eq!(parts["messages"][0]["content"][0]["cache_control"], ephemeral());
    }
}
