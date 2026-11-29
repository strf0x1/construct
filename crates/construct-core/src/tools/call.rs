//! A running tool call's handle on its session: its id and, for a tool that
//! starts work which reports on its own later (a background job), the
//! session's journal and event stream.
//!
//! The design choice: that later work goes through the session's
//! `journal::Writer`, never through storage of the tool's own, so the session
//! is the only journal writer. Tools that need neither take `Tool::call` and
//! never see this.

use super::Catalog;
use crate::event::{Event, Events};
use crate::journal::Writer;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct Call {
    pub id: String,
    sink: Option<(Arc<Writer>, Events)>,
    /// The session's catalog, for a tool that runs other tools (a tool
    /// script's `ctx.tools`, #417). Only the model's own calls carry it, so
    /// a tool run by a tool cannot run more.
    catalog: Option<Arc<Catalog>>,
    /// A call a tool made: its events are journaled, never streamed, since
    /// the UI shows the model's calls.
    quiet: bool,
}

/// Minimum spacing between live `ToolOutput` chunks so runaway output cannot
/// flood the event channel while normal line-by-line commands stream at once.
const STREAM_INTERVAL: Duration = Duration::from_millis(33);
const STREAM_FLUSH_BYTES: usize = 2048;
const STREAM_CAP_BYTES: usize = 4096;

impl Call {
    pub fn new(id: &str, journal: Arc<Writer>, tx: Events) -> Self {
        Self { id: id.to_string(), sink: Some((journal, tx)), catalog: None, quiet: false }
    }

    /// This call, able to run the session's other tools (`catalog`).
    pub fn with_catalog(mut self, catalog: Arc<Catalog>) -> Self {
        self.catalog = Some(catalog);
        self
    }

    /// The session's catalog, when this is one of the model's calls.
    pub fn catalog(&self) -> Option<Arc<Catalog>> {
        self.catalog.clone()
    }

    /// A call this one makes, with its own `id`: same journal, nothing
    /// streamed, and no catalog of its own.
    pub fn child(&self, id: &str) -> Self {
        Self { id: id.to_string(), sink: self.sink.clone(), catalog: None, quiet: true }
    }

    /// The session's journal and event stream, for a tool that starts work
    /// which reports on its own later (`jobs`).
    pub fn sink(&self) -> Option<(Arc<Writer>, Events)> {
        self.sink.clone()
    }

    /// Journal and send one event of the session's own.
    pub fn emit(&self, ev: Event) {
        match &self.sink {
            Some((journal, _)) if self.quiet => journal.record(&ev),
            Some((journal, tx)) => journal.emit(ev, tx),
            None => {}
        }
    }

    /// Send a non-durable live event without journaling it.
    pub fn stream(&self, ev: Event) {
        if let Some((_, tx)) = self.sink.as_ref().filter(|_| !self.quiet) {
            let _ = tx.send(ev);
        }
    }

    /// A throttled live-output emitter for a running command.
    pub fn output_stream(&self) -> OutputStream<'_> {
        OutputStream { call: self, pending: Vec::new(), last: None }
    }

    /// A call with nowhere to stream to (tests, the learning pass).
    pub fn detached(id: &str) -> Self {
        Self { id: id.to_string(), sink: None, catalog: None, quiet: false }
    }
}

/// Coalesces rapid command output chunks into bounded, ~30 fps `ToolOutput`
/// events, while flushing sparse lines immediately.
pub struct OutputStream<'a> {
    call: &'a Call,
    pending: Vec<u8>,
    last: Option<Instant>,
}

impl OutputStream<'_> {
    pub fn push(&mut self, bytes: &[u8]) {
        if self.call.sink.is_none() || self.call.quiet || bytes.is_empty() {
            return;
        }
        self.pending.extend_from_slice(bytes);
        if self.pending.len() > STREAM_CAP_BYTES {
            let drop = self.pending.len() - STREAM_CAP_BYTES;
            self.pending.drain(..drop);
        }
        if self.pending.len() >= STREAM_FLUSH_BYTES || self.last.is_none_or(|t| t.elapsed() >= STREAM_INTERVAL) {
            self.flush();
        }
    }

    /// Resolves once a buffered chunk is due to flush; pends forever when empty.
    pub async fn ready(&self) {
        if self.pending.is_empty() {
            std::future::pending::<()>().await;
        }
        let wait = self.last.map_or(Duration::ZERO, |t| STREAM_INTERVAL.saturating_sub(t.elapsed()));
        tokio::time::sleep(wait).await;
    }

    pub fn flush(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let text = String::from_utf8_lossy(&self.pending).into_owned();
        self.pending.clear();
        self.last = Some(Instant::now());
        self.call.stream(Event::ToolOutput { id: self.call.id.clone(), text });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detached_stream_drops_silently() {
        let call = Call::detached("c1");
        let mut s = call.output_stream();
        s.push(b"hello\n");
        assert!(s.pending.is_empty());
    }
}
