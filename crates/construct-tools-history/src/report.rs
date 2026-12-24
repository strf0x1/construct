//! The `report = "usage"` path for `journal_query`: resolves one session
//! (the named one, or the latest head) in the already-opened read-only
//! connection, parses its rows into journal entries, and renders the pure
//! `construct_core::journal::report::usage_report` over them. It never
//! opens a connection itself, so the read-only guarantees in `lib.rs`
//! cover this path too.

use construct_core::journal::Entry;
use construct_core::tools::{Output, ToolError};
use rusqlite::{Connection, params};

pub(super) fn run(conn: &Connection, session_id: Option<&str>) -> Result<Output, ToolError> {
    let sid = match session_id {
        Some(s) => s.to_string(),
        None => conn
            .query_row("SELECT session_id FROM events WHERE type = 'head' ORDER BY seq DESC LIMIT 1", [], |r| {
                r.get::<_, String>(0)
            })
            .map_err(|_| ToolError::new("not_found", "no sessions in this project's journal"))?,
    };
    let mut stmt = conn
        .prepare("SELECT seq, at_ms, payload FROM events WHERE session_id = ?1 ORDER BY seq")
        .map_err(|e| ToolError::new("error", e.to_string()))?;
    let rows = stmt
        .query_map(params![sid], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? as u64, r.get::<_, String>(2)?)))
        .map_err(|e| ToolError::new("error", e.to_string()))?;
    let mut entries = Vec::new();
    for row in rows {
        let (seq, at_ms, payload) = row.map_err(|e| ToolError::new("error", e.to_string()))?;
        if let Ok(event) = serde_json::from_str(&payload) {
            entries.push(Entry { seq, at_ms, event });
        }
    }
    let report = construct_core::journal::report::usage_report(Some(sid), &entries);
    Ok(Output::plain(report.render()).with_data(serde_json::to_value(&report).unwrap_or_default()))
}
