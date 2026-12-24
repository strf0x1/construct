//! Last-request context composition for the usage report: replay the
//! journal up to the last `Request` and bucket the active messages by
//! system, summary, history and tool results. Falls back to scanning the
//! raw events when replay fails, so a report is still produced.

use super::Entry;
use super::report::ContextComposition;
use crate::event::Event;
use crate::llm::Message;

fn msg_bytes(m: &Message) -> usize {
    let mut n = m.content.as_deref().map_or(0, str::len)
        + m.parts.iter().map(|p| p.text.len()).sum::<usize>()
        + m.reasoning.as_deref().map_or(0, str::len);
    if !m.tool_calls.is_empty() {
        n += serde_json::to_string(&m.tool_calls).map(|s| s.len()).unwrap_or(0);
    }
    if let Some(v) = &m.reasoning_details {
        n += serde_json::to_string(v).map(|s| s.len()).unwrap_or(0);
    }
    n
}

fn summarize(messages: &[Message], summary_text: Option<&str>) -> (usize, usize, usize, usize) {
    let mut sys = 0;
    let mut sum = 0;
    let mut hist = 0;
    let mut tools = 0;
    for m in messages {
        let b = msg_bytes(m);
        if let Some(s) = summary_text
            && !s.is_empty()
            && m.content.as_deref().is_some_and(|c| c.contains(s))
        {
            sum += b;
            continue;
        }
        match m.role.as_str() {
            "system" => sys += b,
            "tool" => tools += b,
            _ => hist += b,
        }
    }
    (sys, sum, hist, tools)
}

pub(super) fn context(entries: &[Entry]) -> ContextComposition {
    let (mut last_request_bytes, mut n_tools) = (None, None);
    let mut end = entries.len();
    for (i, e) in entries.iter().enumerate() {
        if let Event::Request(r) = &e.event {
            last_request_bytes = Some(r.bytes);
            n_tools = Some(r.n_tools);
            end = i + 1;
        }
    }
    let slice = &entries[..end];
    let summary_text: Option<String> = slice.iter().rev().find_map(|e| match &e.event {
        Event::Compacted { cut, .. } => cut.as_ref()?.summary.as_ref().map(|s| s.text.clone()),
        _ => None,
    });
    let (system_bytes, summary_bytes, history_bytes, tool_result_bytes) =
        match crate::context::replay(slice.iter().map(|e| &e.event), crate::context::Check::Lenient) {
            Ok(ctx) => {
                let msgs = ctx.messages().to_vec();
                summarize(&msgs, summary_text.as_deref())
            }
            Err(_) => {
                let mut sys = 0;
                let mut sum = 0;
                let mut hist = 0;
                let mut tools = 0;
                for e in slice {
                    match &e.event {
                        Event::System { message } => sys += msg_bytes(message),
                        Event::User { message } => hist += msg_bytes(message),
                        Event::Assistant { message } => hist += msg_bytes(message),
                        Event::ToolResult { message, .. } => tools += msg_bytes(message),
                        Event::Compacted { cut, .. } => {
                            if let Some(s) = cut.as_ref().and_then(|c| c.summary.as_ref()) {
                                sum += s.text.len() + s.request.as_deref().map_or(0, str::len);
                            }
                        }
                        _ => {}
                    }
                }
                (sys, sum, hist, tools)
            }
        };
    let tools_estimated_bytes = last_request_bytes
        .map(|total| total.saturating_sub((system_bytes + summary_bytes + history_bytes + tool_result_bytes) as u64));
    ContextComposition {
        last_request_bytes,
        n_tools,
        system_bytes,
        summary_bytes,
        history_bytes,
        tool_result_bytes,
        tools_estimated_bytes,
    }
}
