//! Reading the journal back: a session's events after a seq, the newest
//! session in a directory, and the projector that rebuilds the conversation
//! for resume. Rows whose payload this build can't parse (a newer variant,
//! a type it never knew) are skipped, never an error.

use super::Journal;
use crate::event::Event;
use crate::llm::Message;
use anyhow::Result;
use rusqlite::params;
use std::collections::HashSet;

/// One parsed row.
#[derive(Debug, Clone)]
pub struct Entry {
    pub seq: i64,
    pub at_ms: u64,
    pub event: Event,
}

impl Journal {
    /// `session`'s events with seq greater than `seq`, in order. `since(s, 0)`
    /// is the whole session. Intentionally per-session only (ADR 0067);
    /// use `Journal::chain` for fork-aware history.
    pub fn since(&self, session: &str, seq: i64) -> Result<Vec<Entry>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT seq, at_ms, payload FROM events WHERE session_id = ?1 AND seq > ?2 ORDER BY seq")?;
        let rows = st.query_map(params![session, seq], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?))
        })?;
        Ok(rows
            .flatten()
            .filter_map(|(seq, at, payload)| {
                // Upcasting an old payload shape goes here, keyed on the
                // row's `v`, the first time `v` is bumped.
                let event = serde_json::from_str(&payload).ok()?;
                Some(Entry { seq, at_ms: at as u64, event })
            })
            .collect())
    }

    /// Every session id in this journal, oldest head first. Read-only and
    /// tolerant of rows this build cannot parse.
    pub fn sessions(&self) -> Result<Vec<String>> {
        let mut st = self.conn.prepare_cached(
            "SELECT session_id FROM events WHERE type = 'head' GROUP BY session_id ORDER BY min(seq)",
        )?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.flatten().collect())
    }

    /// All `learn_usage` rows as `(session, payload)`, oldest first (#96).
    pub fn learn_usage_rows(&self) -> Result<Vec<(String, crate::event::payload::LearnUsage)>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT session_id, payload FROM events WHERE type = 'learn_usage' ORDER BY seq")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = Vec::new();
        for row in rows.flatten() {
            if let Ok(u) = serde_json::from_str(&row.1) {
                out.push((row.0, u));
            }
        }
        Ok(out)
    }

    /// The highest seq `session` has written.
    pub fn last_seq(&self, session: &str) -> Result<i64> {
        Ok(self
            .conn
            .prepare_cached("SELECT coalesce(max(seq), 0) FROM events WHERE session_id = ?1")?
            .query_row(params![session], |r| r.get(0))?)
    }

    /// The newest session started in `cwd`. Clones and worktrees share a
    /// journal, so "this directory" is narrower than "this project".
    pub fn latest(&self, cwd: &str) -> Result<Option<String>> {
        let mut st = self.conn.prepare_cached("SELECT payload FROM events WHERE type = 'head' ORDER BY seq DESC")?;
        let heads = st.query_map([], |r| r.get::<_, String>(0))?;
        for p in heads.flatten() {
            if let Ok(Event::Head { id, cwd: c, .. }) = serde_json::from_str(&p)
                && c == cwd
            {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    /// Every image blob name any row of every session references — the keep
    /// set of the blob sweep. A picture rides a `user` message's `images` or a
    /// `tool_end`'s, so only rows whose payload mentions `images` are parsed;
    /// a row this build cannot parse contributes nothing, never an error.
    pub fn image_refs(&self) -> Result<HashSet<String>> {
        let mut st = self.conn.prepare_cached("SELECT payload FROM events WHERE payload LIKE '%\"images\"%'")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        let mut refs = HashSet::new();
        for p in rows.flatten() {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&p) else { continue };
            for images in [v.pointer("/message/images"), v.pointer("/images")] {
                let Some(arr) = images.and_then(serde_json::Value::as_array) else { continue };
                for img in arr {
                    if let Some(blob) = img.get("blob").and_then(serde_json::Value::as_str) {
                        refs.insert(blob.to_string());
                    }
                }
            }
        }
        Ok(refs)
    }
}

/// The conversation the session logged, replayed through the strategy the
/// session's head names: every message, not only what the view still shows.
pub fn project<'a>(events: impl IntoIterator<Item = &'a Event> + Clone) -> Result<Vec<Message>> {
    Ok(crate::context::replay(events, crate::context::Check::Lenient)?.log().to_vec())
}
