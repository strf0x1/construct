//! Cache-safe forward tail deduplication for repeated read-only tool results.
//!
//! The one design choice a reader must know: this pass never mutates any
//! earlier message in `history`, so the provider's cached prefix stays 100%
//! byte-identical. Instead, when a newly completed read-only tool call returns
//! bytes identical to an earlier result in the same `effect_epoch` (no
//! intervening mutating tool call or new user turn), the newly appended tail
//! result is folded into a short pointer to the earlier `tool_call_id`.

use crate::llm::{Message, ToolCall};
use serde_json::Value;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// Small outputs are not worth replacing with a pointer.
const MIN_BYTES: usize = 256;
const DUPLICATE_MARK: &str = "[unchanged duplicate of ";
const ELIDED_MARK: &str = "[elided to save context:";

#[derive(PartialEq, Eq, Hash)]
struct DedupKey {
    epoch: usize,
    name: String,
    args: String,
    hash: u64,
    len: usize,
}

/// Fold newly completed read-only outputs in `batch` that repeat an earlier
/// byte-identical output from the same `effect_epoch`.
///
/// `history` is the current view (`self.context.messages()`), which already
/// ends with the assistant message carrying `batch`'s tool calls; that
/// trailing assistant message is excluded from the prefix walk and processed
/// per-call alongside `batch` so intra-batch read/write ordering is exact.
pub(super) fn dedup_tail(
    history: &[Message],
    batch: &[(ToolCall, bool, String)],
    is_readonly: impl Fn(&str) -> bool,
) -> Vec<String> {
    let prefix_len = match history.last() {
        Some(m) if m.role == "assistant" && m.tool_calls.len() == batch.len() => history.len().saturating_sub(1),
        _ => history.len(),
    };
    let prefix = history.get(..prefix_len).unwrap_or_default();

    let mut effect_epoch = 0usize;
    let mut pending: HashMap<&str, (String, String, usize)> = HashMap::new();
    let mut seen: HashMap<DedupKey, (String, String)> = HashMap::new();

    for m in prefix {
        if m.role == "user" {
            // Between user turns the human or external tools may have edited disk.
            effect_epoch = effect_epoch.saturating_add(1);
            continue;
        }
        if m.role == "assistant" && !m.tool_calls.is_empty() {
            for c in &m.tool_calls {
                if is_readonly(&c.function.name) {
                    pending.insert(
                        c.id.as_str(),
                        (c.function.name.clone(), canonical_args(&c.function.arguments), effect_epoch),
                    );
                } else {
                    effect_epoch = effect_epoch.saturating_add(1);
                }
            }
            continue;
        }
        if m.role != "tool" {
            continue;
        }
        let Some((name, args, epoch)) = m.tool_call_id.as_deref().and_then(|id| pending.remove(id)) else {
            continue;
        };
        let body = m.content.as_deref().unwrap_or_default();
        if !eligible(body) {
            continue;
        }
        let key = DedupKey { epoch, name, args, hash: hash_str(body), len: body.len() };
        seen.entry(key).or_insert_with(|| (m.tool_call_id.clone().unwrap_or_default(), body.to_string()));
    }

    let mut out = Vec::with_capacity(batch.len());
    for (call, ok, output) in batch {
        if !is_readonly(&call.function.name) {
            effect_epoch = effect_epoch.saturating_add(1);
            out.push(output.clone());
            continue;
        }
        if !*ok || !eligible(output) {
            out.push(output.clone());
            continue;
        }
        let key = DedupKey {
            epoch: effect_epoch,
            name: call.function.name.clone(),
            args: canonical_args(&call.function.arguments),
            hash: hash_str(output),
            len: output.len(),
        };
        if let Some((earlier_id, earlier_body)) = seen.get(&key) {
            // Exact byte check fails closed on any hash collision.
            if earlier_body == output {
                let receipt =
                    format!("{DUPLICATE_MARK}{earlier_id} ({} bytes); content already in context above]", output.len());
                if receipt.len() < output.len() {
                    out.push(receipt);
                    continue;
                }
            }
        } else {
            seen.insert(key, (call.id.clone(), output.clone()));
        }
        out.push(output.clone());
    }
    out
}

fn eligible(body: &str) -> bool {
    body.len() >= MIN_BYTES
        && !body.starts_with("Error:")
        && !body.contains(ELIDED_MARK)
        && !body.contains(DUPLICATE_MARK)
}

fn hash_str(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn canonical_args(args: &str) -> String {
    fn sort(v: Value) -> Value {
        match v {
            Value::Object(m) => {
                let mut kv: Vec<(String, Value)> = m.into_iter().map(|(k, v)| (k, sort(v))).collect();
                kv.sort_by(|a, b| a.0.cmp(&b.0));
                Value::Object(kv.into_iter().collect())
            }
            Value::Array(a) => Value::Array(a.into_iter().map(sort).collect()),
            v => v,
        }
    }
    serde_json::from_str::<Value>(args).map_or_else(|_| args.trim().to_string(), |v| sort(v).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::FunctionCall;

    fn call(id: &str, name: &str, args: &str) -> ToolCall {
        ToolCall {
            id: id.into(),
            kind: "function".into(),
            function: FunctionCall { name: name.into(), arguments: args.into() },
            extra_content: None,
        }
    }

    fn assistant(calls: Vec<ToolCall>) -> Message {
        Message { tool_calls: calls, ..Message::text("assistant", "") }
    }

    fn ro(name: &str) -> bool {
        matches!(name, "read" | "grep" | "glob")
    }

    #[test]
    fn folds_identical_read_in_same_epoch_without_touching_prefix() {
        let body = "line of code\n".repeat(40);
        let c1 = call("c1", "read", r#"{"path":"a.rs","offset":1}"#);
        let c2 = call("c2", "read", r#"{"offset":1,"path":"a.rs"}"#);
        let history = vec![
            Message::user("check a.rs"),
            assistant(vec![c1.clone()]),
            Message::tool("c1", body.clone()),
            assistant(vec![c2.clone()]),
        ];
        let out = dedup_tail(&history, &[(c2, true, body.clone())], ro);
        assert_eq!(out.len(), 1);
        assert!(out[0].starts_with(DUPLICATE_MARK), "{}", out[0]);
        assert!(out[0].contains("c1"), "{}", out[0]);
        // Prefix message is untouched.
        assert_eq!(history[2].content.as_deref(), Some(body.as_str()));
    }

    #[test]
    fn mutation_or_user_turn_advances_epoch_and_keeps_fresh_read() {
        let body = "line of code\n".repeat(40);
        let c1 = call("c1", "read", r#"{"path":"a.rs"}"#);
        let w1 = call("w1", "edit", r#"{"path":"a.rs"}"#);
        let c2 = call("c2", "read", r#"{"path":"a.rs"}"#);
        let history = vec![
            Message::user("edit a.rs"),
            assistant(vec![c1]),
            Message::tool("c1", body.clone()),
            assistant(vec![w1]),
            Message::tool("w1", "ok"),
            assistant(vec![c2.clone()]),
        ];
        let out = dedup_tail(&history, &[(c2.clone(), true, body.clone())], ro);
        assert_eq!(out, vec![body.clone()]);

        // A new user turn also resets the epoch.
        let history_user = vec![
            Message::user("first"),
            assistant(vec![call("c1", "read", r#"{"path":"a.rs"}"#)]),
            Message::tool("c1", body.clone()),
            Message::user("second"),
            assistant(vec![c2.clone()]),
        ];
        assert_eq!(dedup_tail(&history_user, &[(c2, true, body.clone())], ro), vec![body]);
    }

    #[test]
    fn intra_batch_write_blocks_dedup_while_pure_duplicate_reads_fold() {
        let body = "line of code\n".repeat(40);
        let r1 = call("r1", "read", r#"{"path":"a.rs"}"#);
        let r2 = call("r2", "read", r#"{"path":"a.rs"}"#);
        let w1 = call("w1", "write", r#"{"path":"a.rs"}"#);
        let r3 = call("r3", "read", r#"{"path":"a.rs"}"#);
        let history = vec![Message::user("go"), assistant(vec![r1.clone(), r2.clone(), w1.clone(), r3.clone()])];
        let out = dedup_tail(
            &history,
            &[(r1, true, body.clone()), (r2, true, body.clone()), (w1, true, "ok".into()), (r3, true, body.clone())],
            ro,
        );
        assert_eq!(out[0], body);
        assert!(out[1].starts_with(DUPLICATE_MARK) && out[1].contains("r1"), "{}", out[1]);
        assert_eq!(out[2], "ok");
        assert_eq!(out[3], body, "read after write in the same batch must not dedup");
    }
}
