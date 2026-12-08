//! Sticky per-client HTTP 400 fallback for optional local-model wire
//! parameters (`prompt_cache_key`, `min_p`, `presence_penalty`).
//!
//! The one design choice a reader must know: when a server rejects one of
//! these optional fields with HTTP 400 before streaming any bytes, the client
//! remembers that rejection for the rest of the process and retries once
//! without the field, while leaving core fields (`stream_options`,
//! `max_tokens`, `temperature`) and ADR 0082 effort fields
//! (`EffortRejected`) to their existing contracts.

use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};

/// Process-local capabilities learned from HTTP 400 rejections on one client.
#[derive(Default)]
pub(super) struct Learned {
    drop_prompt_cache_key: AtomicBool,
    drop_min_p: AtomicBool,
    drop_presence_penalty: AtomicBool,
}

impl Learned {
    /// Remove any optional fields this endpoint already rejected.
    pub(super) fn apply(&self, body: &mut Value) {
        let Some(obj) = body.as_object_mut() else { return };
        for (key, flag) in self.fields() {
            if flag.load(Ordering::Relaxed) {
                obj.remove(key);
            }
        }
    }

    /// If `err_text` from an HTTP 400 names an optional field that `body`
    /// actually sent (and we have not already dropped it), mark it sticky-off
    /// and return `(field_name, rebuilt_body)` for an immediate retry.
    pub(super) fn learn_from_400(&self, body: &[u8], err_text: &str) -> Option<(&'static str, Vec<u8>)> {
        let lower = err_text.to_ascii_lowercase();
        let mut v: Value = serde_json::from_slice(body).ok()?;
        let obj = v.as_object_mut()?;
        for (key, flag) in self.fields() {
            if obj.contains_key(key) && lower.contains(key) && !flag.swap(true, Ordering::Relaxed) {
                obj.remove(key);
                return serde_json::to_vec(&v).ok().map(|bytes| (key, bytes));
            }
        }
        None
    }

    fn fields(&self) -> [(&'static str, &AtomicBool); 3] {
        [
            ("prompt_cache_key", &self.drop_prompt_cache_key),
            ("min_p", &self.drop_min_p),
            ("presence_penalty", &self.drop_presence_penalty),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn learns_rejected_optional_param_once_and_strips_future_bodies() {
        let learned = Learned::default();
        let raw = serde_json::to_vec(&json!({
            "model": "m",
            "min_p": 0.05,
            "prompt_cache_key": "construct-1-1",
            "messages": []
        }))
        .unwrap();
        let (key, retry) = learned
            .learn_from_400(&raw, r#"{"error":{"message":"Unknown field 'prompt_cache_key'"}}"#)
            .expect("should learn");
        assert_eq!(key, "prompt_cache_key");
        let parsed: Value = serde_json::from_slice(&retry).unwrap();
        assert!(parsed.get("prompt_cache_key").is_none());
        assert_eq!(parsed["min_p"], 0.05);

        // Second rejection for the same key does not loop.
        assert!(learned.learn_from_400(&raw, "Unknown field 'prompt_cache_key'").is_none());

        // Future bodies have the learned field stripped before sending.
        let mut next = json!({ "prompt_cache_key": "construct-1-1", "min_p": 0.05 });
        learned.apply(&mut next);
        assert!(next.get("prompt_cache_key").is_none());
        assert_eq!(next["min_p"], 0.05);
    }
}
