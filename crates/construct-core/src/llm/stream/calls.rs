//! Tool-call fragment assembly over a streaming SSE response: maps wire
//! indices to logical slots, remaps index collisions instead of overwriting
//! earlier calls, groups missing-index deltas by id, and accepts both string
//! and JSON object/array argument fragments.

use super::super::notes::{self, Notes};
use super::super::{Delta, FunctionCall, ToolCall};
use serde_json::Value;
use std::collections::BTreeMap;
use tokio::sync::mpsc;

/// The key of provider data on a tool call (Gemini's thought signature).
const EXTRA: &str = "extra_content";

#[derive(Default)]
pub(super) struct CallSlots {
    calls: BTreeMap<usize, (String, String, String)>,
    /// Wire `index` -> logical slot in `calls`, remapped when a server reuses
    /// an index for a new tool-call id so both calls stay intact.
    wire_slot: BTreeMap<usize, usize>,
    next_slot: usize,
    /// A call's `extra_content`, by logical slot, as the provider last sent it.
    extras: BTreeMap<usize, Value>,
}

impl CallSlots {
    pub(super) fn feed(&mut self, calls: &[Value], tx: Option<&mpsc::UnboundedSender<Delta>>, notes: &mut dyn Notes) {
        for c in calls {
            let incoming_id = c.get("id").and_then(Value::as_str).filter(|id| !id.is_empty());
            let slot = self.resolve_slot(c.get("index").and_then(Value::as_u64), incoming_id, notes);
            let entry = self.calls.entry(slot).or_default();
            if let Some(id) = incoming_id {
                entry.0 = id.to_string();
            }
            if let Some(x) = c.get(EXTRA).filter(|x| !x.is_null()) {
                self.extras.insert(slot, x.clone());
            }
            if let Some(f) = c.get("function") {
                if let Some(n) = f.get("name").and_then(Value::as_str)
                    && !n.is_empty()
                    && entry.1.is_empty()
                {
                    entry.1 = n.to_string();
                    if let Some(tx) = tx {
                        let _ = tx.send(Delta::ToolStarted { name: n.to_string() });
                    }
                }
                if let Some(a) = f.get("arguments") {
                    if let Some(s) = a.as_str() {
                        entry.2.push_str(s);
                    } else if a.is_object() || a.is_array() {
                        entry.2.push_str(&a.to_string());
                    }
                }
            }
        }
    }

    fn resolve_slot(&mut self, wire_index: Option<u64>, incoming_id: Option<&str>, notes: &mut dyn Notes) -> usize {
        let mut alloc = || {
            let slot = self.next_slot.max(self.calls.keys().next_back().map_or(0, |k| k + 1));
            self.next_slot = slot + 1;
            slot
        };
        let Some(raw) = wire_index.map(|i| i as usize) else {
            return match incoming_id {
                Some(id) => self
                    .calls
                    .iter()
                    .find_map(|(&slot, (existing, _, _))| (existing == id).then_some(slot))
                    .unwrap_or_else(alloc),
                None => self.calls.keys().next_back().copied().unwrap_or_else(alloc),
            };
        };
        let slot = self.wire_slot.get(&raw).copied().unwrap_or(raw);
        if let Some(id) = incoming_id
            && let Some((existing, _, _)) = self.calls.get(&slot)
            && !existing.is_empty()
            && existing != id
        {
            notes.record(notes::INDEX_COLLISION, &format!("index {raw}: {existing} then {id}"));
            let fresh = alloc();
            self.wire_slot.insert(raw, fresh);
            return fresh;
        }
        self.wire_slot.entry(raw).or_insert(slot);
        self.next_slot = self.next_slot.max(slot + 1);
        slot
    }

    pub(super) fn finish(mut self) -> Vec<ToolCall> {
        self.calls
            .into_iter()
            .filter(|(_, (_, name, _))| !name.is_empty())
            .map(|(i, (id, name, args))| ToolCall {
                id: if id.is_empty() { format!("call_{i}") } else { id },
                kind: "function".into(),
                function: FunctionCall { name, arguments: if args.trim().is_empty() { "{}".into() } else { args } },
                extra_content: self.extras.remove(&i),
            })
            .collect()
    }
}
