//! Prefix-break attribution for prompt-cache diagnostics.
//!
//! The one design choice a reader must know: the first request of a session
//! establishes the baseline and emits nothing; later requests emit one `cache`
//! `prefix_break` note only when the model, system prompt, tool definitions,
//! or a compaction cut actually altered the prefix since the last request.

use super::Agent;
use crate::journal::notes::Kind;
use crate::llm::Message;
use serde_json::Value;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// Something invalidated the prompt prefix between consecutive model calls.
pub(super) const PREFIX_BREAK: Kind = Kind { class: "cache", name: "prefix_break", cap: 20 };

impl Agent {
    /// Record a `cache/prefix_break` note if the outgoing request diverged from
    /// the previous request's prefix.
    pub(super) fn observe_prefix(&mut self, defs: &[Value]) {
        let reasons = self.prefix.observe(&self.cfg.model, defs, self.context.messages());
        if !reasons.is_empty() {
            self.notes.record(PREFIX_BREAK, &reasons.join(", "));
        }
    }
}

#[derive(Default)]
pub(super) struct Tracker {
    model: Option<String>,
    system: Option<u64>,
    tools: Option<u64>,
    compacted: bool,
}

impl Tracker {
    /// Remember that a compaction or context cut rewrote history before the
    /// next model call.
    pub(super) fn note_compaction(&mut self) {
        self.compacted = true;
    }

    /// Observe the outgoing request's prefix inputs and return any reasons the
    /// prefix diverged from the previous request. Empty on the first call.
    pub(super) fn observe(&mut self, model: &str, defs: &[Value], messages: &[Message]) -> Vec<&'static str> {
        let sys_hash = messages.first().filter(|m| m.role == "system").map(hash_system);
        let tools_hash = hash_defs(defs);
        let compacted = std::mem::take(&mut self.compacted);

        let Some(prev_tools) = self.tools else {
            self.model = Some(model.to_string());
            self.system = sys_hash;
            self.tools = Some(tools_hash);
            return Vec::new();
        };

        let mut reasons = Vec::new();
        if self.model.as_deref() != Some(model) {
            reasons.push("model_changed");
            self.model = Some(model.to_string());
        }
        if self.system != sys_hash {
            reasons.push("system_changed");
            self.system = sys_hash;
        }
        if prev_tools != tools_hash {
            reasons.push("tools_changed");
            self.tools = Some(tools_hash);
        }
        if compacted {
            reasons.push("compaction");
        }
        reasons
    }
}

fn hash_system(m: &Message) -> u64 {
    let mut h = DefaultHasher::new();
    m.content.hash(&mut h);
    for p in &m.parts {
        p.text.hash(&mut h);
    }
    h.finish()
}

fn hash_defs(defs: &[Value]) -> u64 {
    let mut h = DefaultHasher::new();
    if let Ok(bytes) = serde_json::to_vec(defs) {
        bytes.hash(&mut h);
    }
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn first_request_is_baseline_and_stable_followups_report_nothing() {
        let mut t = Tracker::default();
        let defs = vec![json!({"type": "function", "function": {"name": "read"}})];
        let msgs = vec![Message::system("sys"), Message::user("hi")];
        assert!(t.observe("m1", &defs, &msgs).is_empty());
        assert!(t.observe("m1", &defs, &msgs).is_empty());
    }

    #[test]
    fn reports_tools_model_system_and_compaction_breaks() {
        let mut t = Tracker::default();
        let defs1 = vec![json!({"type": "function", "function": {"name": "read"}})];
        let defs2 = vec![
            json!({"type": "function", "function": {"name": "read"}}),
            json!({"type": "function", "function": {"name": "web_fetch"}}),
        ];
        let msgs1 = vec![Message::system("sys-1")];
        let msgs2 = vec![Message::system("sys-2")];
        assert!(t.observe("m1", &defs1, &msgs1).is_empty());
        assert_eq!(t.observe("m1", &defs2, &msgs1), vec!["tools_changed"]);
        t.note_compaction();
        assert_eq!(t.observe("m2", &defs2, &msgs2), vec!["model_changed", "system_changed", "compaction"]);
        assert!(t.observe("m2", &defs2, &msgs2).is_empty());
    }
}
