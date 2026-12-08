//! Tool-call id normalization: ensures every tool call on an assistant message
//! carries a non-empty id that is unique within its batch and across prior
//! session history, so strict providers never reject duplicate or reused
//! `tool_call_id`s on the next turn.
//!
//! The one design choice a reader must know: when every id in the batch is
//! already valid and unseen (the common case), this returns immediately with
//! no heap allocations.

use super::Agent;
use crate::llm::{Message, ToolCall};
use std::collections::{HashMap, HashSet};

impl Agent {
    pub(super) fn normalize_tool_ids(&self, message: &mut Message) {
        normalize(&mut message.tool_calls, self.context.log());
    }
}

fn historical_ids(history: &[Message]) -> impl Iterator<Item = &str> {
    history.iter().flat_map(|m| {
        m.tool_calls.iter().map(|c| c.id.as_str()).chain(m.tool_call_id.as_deref()).filter(|id| !id.trim().is_empty())
    })
}

fn normalize(calls: &mut [ToolCall], history: &[Message]) {
    if calls.is_empty() {
        return;
    }
    let needs_repair = {
        let mut batch_seen: HashSet<&str> = HashSet::with_capacity(calls.len());
        calls.iter().any(|c| c.id.trim().is_empty() || !batch_seen.insert(c.id.as_str()))
            || historical_ids(history).any(|prior| batch_seen.contains(prior))
    };
    if !needs_repair {
        return;
    }
    let historical: HashSet<String> = historical_ids(history).map(str::to_owned).collect();
    let mut reserved = historical.clone();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for c in calls.iter() {
        if !c.id.trim().is_empty() {
            *counts.entry(c.id.clone()).or_default() += 1;
            reserved.insert(c.id.clone());
        }
    }
    let turn = history.len();
    for (idx, c) in calls.iter_mut().enumerate() {
        let invalid =
            c.id.trim().is_empty() || counts.get(&c.id).copied().unwrap_or_default() > 1 || historical.contains(&c.id);
        if !invalid {
            continue;
        }
        let base = format!("call_m{turn}_{idx}");
        let mut candidate = base.clone();
        let mut n = 0usize;
        while reserved.contains(&candidate) {
            n = n.saturating_add(1);
            candidate = format!("{base}_{n}");
        }
        reserved.insert(candidate.clone());
        c.id = candidate;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::FunctionCall;

    fn call(id: &str) -> ToolCall {
        ToolCall {
            id: id.into(),
            kind: "function".into(),
            function: FunctionCall { name: "read".into(), arguments: "{}".into() },
            extra_content: None,
        }
    }

    #[test]
    fn leaves_valid_unique_ids_unchanged() {
        let history = vec![Message::tool("c0", "ok")];
        let mut calls = vec![call("c1"), call("c2")];
        normalize(&mut calls, &history);
        assert_eq!((calls[0].id.as_str(), calls[1].id.as_str()), ("c1", "c2"));
    }

    #[test]
    fn repairs_empty_duplicate_and_historically_reused_ids() {
        let history =
            vec![Message { tool_calls: vec![call("c0")], ..Message::text("assistant", "") }, Message::tool("c0", "ok")];
        let mut calls = vec![call("c0"), call("dup"), call("dup"), call("  "), call("keep")];
        normalize(&mut calls, &history);
        let ids: Vec<&str> = calls.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids[4], "keep", "unaffected valid id stays untouched");
        assert!(ids.iter().all(|id| !id.trim().is_empty() && *id != "c0"), "{ids:?}");
        let unique: HashSet<&str> = ids.iter().copied().collect();
        assert_eq!(unique.len(), ids.len(), "every id is unique: {ids:?}");
    }
}
