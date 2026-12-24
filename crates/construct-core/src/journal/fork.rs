//! Fork-by-reference sessions (ADR 0067): a fork is a new session whose
//! head names a parent session and an inclusive cut seq; reads walk the
//! parent's rows through the cut, recursively, then the fork's own rows.
//! Parent rows are never copied, modified or deleted.

use super::{
    Entry, Journal, new_id, validate_directory,
    writer::{self, Writer},
};
use crate::event::{Event, SessionOrigin};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::params;
use std::collections::HashSet;
use std::path::Path;

const MAX_FORK_DEPTH: usize = 64;

pub fn new_head(
    id: String,
    cwd: String,
    model: String,
    manifest: crate::manifest::Manifest,
    origin: Option<SessionOrigin>,
) -> Event {
    Event::Head {
        id,
        harness: "construct".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        cwd,
        model,
        manifest,
        parent_session: None,
        parent_call_id: None,
        origin: origin.map(Box::new),
        fork_of: None,
        fork_seq: None,
    }
}

pub fn fork_head(
    id: String,
    cwd: String,
    model: String,
    manifest: crate::manifest::Manifest,
    fork_of: String,
    fork_seq: i64,
) -> Event {
    Event::Head {
        id,
        harness: "construct".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        cwd,
        model,
        manifest,
        parent_session: None,
        parent_call_id: None,
        origin: None,
        fork_of: Some(fork_of),
        fork_seq: Some(fork_seq),
    }
}

/// The last `Event::Head` in `entries` (the session's own head).
fn own_head(entries: &[Entry]) -> Option<&Event> {
    entries.iter().rev().find_map(|e| match &e.event {
        Event::Head { .. } => Some(&e.event),
        _ => None,
    })
}

pub fn fork_info(entries: &[Entry]) -> Option<(String, i64)> {
    match own_head(entries)? {
        Event::Head { fork_of: Some(parent), fork_seq: Some(seq), .. } => Some((parent.clone(), *seq)),
        _ => None,
    }
}

impl Journal {
    fn since_upto(&self, session: &str, max_seq: Option<i64>) -> Result<Vec<Entry>> {
        let mut st = self.conn.prepare_cached(
            "SELECT seq, at_ms, payload FROM events WHERE session_id = ?1 AND (?2 IS NULL OR seq <= ?2) ORDER BY seq",
        )?;
        let rows = st.query_map(params![session, max_seq], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?))
        })?;
        Ok(rows
            .flatten()
            .filter_map(|(seq, at, payload)| {
                serde_json::from_str(&payload).ok().map(|event| Entry { seq, at_ms: at as u64, event })
            })
            .collect())
    }

    fn strict_upto(&self, session: &str, max_seq: Option<i64>) -> Result<Vec<Entry>> {
        let mut st = self.conn.prepare_cached(
            "SELECT seq, at_ms, v, payload FROM events WHERE session_id = ?1 AND (?2 IS NULL OR seq <= ?2) ORDER BY seq",
        )?;
        let rows = st.query_map(params![session, max_seq], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?))
        })?;
        let mut out = vec![];
        for row in rows {
            let (seq, at_ms, v, payload) = row?;
            ensure!(v == super::PAYLOAD_V, "session {session}, row {seq}: unsupported payload version {v}");
            let event = serde_json::from_str(&payload)
                .with_context(|| format!("session {session}, row {seq}: unreadable or incompatible history"))?;
            out.push(Entry { seq, at_ms: at_ms as u64, event });
        }
        ensure!(!out.is_empty(), "no session {session} in {}", self.file.display());
        Ok(out)
    }

    fn chain_inner(
        &self,
        session: &str,
        cap: Option<i64>,
        strict: bool,
        visited: &mut HashSet<String>,
        depth: usize,
    ) -> Result<Vec<Entry>> {
        if depth > MAX_FORK_DEPTH {
            bail!("fork depth exceeds {MAX_FORK_DEPTH} involving {session}");
        }
        if !visited.insert(session.to_string()) {
            bail!("fork cycle involving {session}");
        }
        let own = if strict { self.strict_upto(session, cap)? } else { self.since_upto(session, cap)? };
        if own.is_empty() {
            if strict {
                bail!("no session {session} in {}", self.file.display());
            }
            return Ok(own);
        }
        let Some((parent, cut)) = own.first().and_then(|e| match &e.event {
            Event::Head { fork_of: Some(p), fork_seq: Some(c), .. } => Some((p.clone(), *c)),
            _ => None,
        }) else {
            return Ok(own);
        };
        ensure!(cut >= 0, "fork seq {cut} is negative");
        let parent_cap = match cap {
            Some(c) => Some(c.min(cut)),
            None => Some(cut),
        };
        let parent_rows = self.chain_inner(&parent, parent_cap, strict, visited, depth + 1)?;
        if strict {
            ensure!(!parent_rows.is_empty(), "fork parent {parent} is missing or empty");
            ensure!(
                parent_rows.first().is_some_and(|e| matches!(e.event, Event::Head { .. })),
                "fork parent {parent} has no head"
            );
        }
        Ok(parent_rows.into_iter().chain(own).collect())
    }

    pub fn chain(&self, session: &str) -> Result<Vec<Entry>> {
        self.chain_inner(session, None, false, &mut HashSet::new(), 0)
    }

    pub fn chain_strict(&self, session: &str) -> Result<Vec<Entry>> {
        self.chain_inner(session, None, true, &mut HashSet::new(), 0)
    }
}

impl Writer {
    pub fn fork(
        file: &Path,
        parent: &str,
        cut_seq: Option<i64>,
        cwd: &Path,
        model: String,
        manifest: crate::manifest::Manifest,
    ) -> Result<(Self, Event)> {
        let mut db = Journal::open(file)?;
        ensure!(!writer::in_use(file, parent), "session {parent} is in use by another process; wait for it to exit");
        let parent_rows = db.strict(parent)?;
        validate_directory(&parent_rows, cwd)?;
        let seq = cut_seq.unwrap_or_else(|| db.last_seq(parent).unwrap_or(0));
        ensure!(seq > 0, "fork seq {seq} is before session {parent} started");
        ensure!(
            parent_rows.iter().any(|e| e.seq <= seq && matches!(e.event, Event::Head { .. })),
            "fork seq {seq} is before session {parent} started"
        );
        let fork_id = new_id();
        let ownership = writer::ownership(file, &fork_id)?;
        let head = fork_head(fork_id.clone(), cwd.display().to_string(), model, manifest, parent.to_string(), seq);
        db.append(&fork_id, &head)?;
        let chain = db.chain_strict(&fork_id)?;
        db.recover(&fork_id, &chain)?;
        Ok((Self::from_parts(fork_id, db, ownership), head))
    }
}
