//! Incremental Server-Sent Events (SSE) parser for MCP Streamable HTTP and
//! legacy HTTP+SSE transports (#520).
//!
//! The design choice: operate on arbitrary byte chunks without assuming a
//! chunk ends on a newline or UTF-8 boundary, preserve multi-line `data:`
//! fields joined by `\n`, ignore comments and empty priming events, and flush
//! a trailing event at EOF if the server closed without a final blank line.

/// One decoded SSE event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SseEvent {
    pub event: Option<String>,
    pub data: String,
    pub id: Option<String>,
}

/// Incremental SSE decoder fed raw HTTP body chunks.
#[derive(Default)]
pub(super) struct SseDecoder {
    buf: Vec<u8>,
    event: Option<String>,
    data: Vec<String>,
    id: Option<String>,
}

impl SseDecoder {
    /// Feed a chunk of bytes and return any complete SSE events decoded so far.
    pub(super) fn push(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let mut line_bytes: Vec<u8> = self.buf.drain(..=pos).collect();
            if line_bytes.last() == Some(&b'\n') {
                line_bytes.pop();
            }
            if line_bytes.last() == Some(&b'\r') {
                line_bytes.pop();
            }
            let line = String::from_utf8_lossy(&line_bytes);
            if let Some(ev) = self.feed_line(&line) {
                out.push(ev);
            }
        }
        out
    }

    /// Flush any remaining partial line and buffered event at EOF.
    pub(super) fn finish(&mut self) -> Vec<SseEvent> {
        let mut out = Vec::new();
        if !self.buf.is_empty() {
            let mut rest = std::mem::take(&mut self.buf);
            if rest.last() == Some(&b'\r') {
                rest.pop();
            }
            let line = String::from_utf8_lossy(&rest);
            if let Some(ev) = self.feed_line(&line) {
                out.push(ev);
            }
        }
        if let Some(ev) = self.dispatch() {
            out.push(ev);
        }
        out
    }

    fn feed_line(&mut self, line: &str) -> Option<SseEvent> {
        if line.is_empty() {
            return self.dispatch();
        }
        if line.starts_with(':') {
            return None;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, rest)) => (f, rest.strip_prefix(' ').unwrap_or(rest)),
            None => (line, ""),
        };
        match field {
            "event" => self.event = Some(value.to_string()),
            "data" => self.data.push(value.to_string()),
            "id" if !value.contains('\0') => self.id = Some(value.to_string()),
            _ => {}
        }
        None
    }

    fn dispatch(&mut self) -> Option<SseEvent> {
        let event = self.event.take();
        let id = self.id.take();
        if self.data.is_empty() {
            return None;
        }
        let data = std::mem::take(&mut self.data).join("\n");
        Some(SseEvent { event, data, id })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_chunked_crlf_multiline_and_eof_events() {
        let mut dec = SseDecoder::default();
        let mut events = Vec::new();
        // Split right across CRLF, multi-line data, comments, and event types.
        for chunk in [
            b": keepalive\r\n" as &[u8],
            b"event: endpoint\r\n",
            b"data: /messages?session=1\r",
            b"\n\r\n",
            b"id: 42\ndata: {\"a\":\n",
            b"data: 1}\n\n",
            b"data: trailing-at-eof",
        ] {
            events.extend(dec.push(chunk));
        }
        events.extend(dec.finish());
        assert_eq!(
            events,
            vec![
                SseEvent { event: Some("endpoint".into()), data: "/messages?session=1".into(), id: None },
                SseEvent { event: None, data: "{\"a\":\n1}".into(), id: Some("42".into()) },
                SseEvent { event: None, data: "trailing-at-eof".into(), id: None },
            ]
        );
    }

    #[test]
    fn empty_priming_event_without_data_is_ignored() {
        let mut dec = SseDecoder::default();
        let events = dec.push(b"id: prime-1\n\nevent: message\ndata: {}\n\n");
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].event.as_deref(), Some("message"));
        assert_eq!(events[0].data, "{}");
    }
}
