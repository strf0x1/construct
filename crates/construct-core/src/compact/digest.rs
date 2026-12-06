//! Deterministic, model-free fallback cut (#452): when the summarizer is
//! refused or in backoff, older rounds are still dropped so compaction reaches
//! its target instead of thrashing on an elide that stops short.
//!
//! The one design choice a reader must know: extraction inspects tool calls by
//! JSON argument shape (`path`, `command`, write keys) and result text (`[exit N]`,
//! `Error:`), never by hardcoded tool wire names, so `compact` stays independent
//! of `tools` and works across builtin, script and MCP tools alike.

use super::summary::{FILLER, first_unsummarized, is_summary, pinned_request, strip_summary_body};
use super::{Cut, ELIDED, Summary, apply, apply_elide, rounds, summary_allowance};
use crate::config::CompactionConfig;
use crate::llm::Message;
use crate::text::{head, truncate};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

const HEADER: &str = "[Mechanical digest: summarizer unavailable; older rounds were dropped.]";
const MINIMAL: &str = "[Mechanical digest: older rounds were dropped to fit the context window.]";
const MAX_DIGEST_CHARS: usize = 8000;
const MAX_FILES: usize = 40;
const MAX_COMMANDS: usize = 30;
const MAX_CMD_CHARS: usize = 120;
const MAX_PLAN_CHARS: usize = 1200;
const WRITE_KEYS: [&str; 6] = ["content", "old_string", "new_string", "edits", "patch", "diff"];

/// Plan a deterministic cut that drops `1..upto` and replaces them with a
/// mechanical digest, keeping up to `keep_rounds` (shrinking toward 1 and
/// tightening the digest budget if needed to reach `target`). Returns `None`
/// only when no older rounds exist before the newest round.
pub fn cut(
    msgs: &[Message],
    elide: &[String],
    size: &dyn Fn(&[Message]) -> u64,
    budget: u64,
    policy: &CompactionConfig,
    bytes_per_token: f64,
) -> Option<Cut> {
    let elided = apply_elide(msgs, elide);
    let target = (policy.target as f64 * budget as f64) as u64;
    let rounds = rounds(&elided);
    let first = first_unsummarized(&elided);
    let max_chars =
        ((summary_allowance(budget) as f64 * bytes_per_token.clamp(1.0, 4.0)) as usize).min(MAX_DIGEST_CHARS);

    let mut best: Option<(Cut, u64)> = None;
    let mut last_upto: Option<usize> = None;
    for keep in (1..=policy.keep_rounds.max(1)).rev() {
        let Some(&upto) = rounds.len().checked_sub(keep).and_then(|i| rounds.get(i)) else { continue };
        if upto <= first {
            continue;
        }
        last_upto = Some(upto);
        let text = render(&msgs[1..upto], max_chars);
        let candidate = Cut {
            elide: elide.to_vec(),
            summary: Some(Summary { upto, text, request: pinned_request(&elided, upto) }),
        };
        let after = size(&apply(msgs.to_vec(), &candidate));
        if best.as_ref().is_none_or(|(_, b)| after < *b) {
            best = Some((candidate, after));
        }
        if after <= target {
            return best.map(|(c, _)| c);
        }
    }

    // Even `keep = 1` with the full digest missed `target`: tighten the digest
    // before accepting `reached = false`.
    if let Some(upto) = last_upto {
        for cap in [max_chars / 4, 0] {
            let text = render(&msgs[1..upto], cap);
            let candidate = Cut {
                elide: elide.to_vec(),
                summary: Some(Summary { upto, text, request: pinned_request(&elided, upto) }),
            };
            let after = size(&apply(msgs.to_vec(), &candidate));
            if best.as_ref().is_none_or(|(_, b)| after < *b) {
                best = Some((candidate, after));
            }
            if after <= target {
                break;
            }
        }
    }

    best.map(|(c, _)| c)
}

/// Build a bounded mechanical digest of dropped messages `msgs[1..upto]`:
/// files edited and read, commands run with exit codes, the last plan/todo
/// text, and a capped carry-forward of any earlier summary.
pub fn render(dropped: &[Message], max_chars: usize) -> String {
    if max_chars < HEADER.len() {
        return MINIMAL.into();
    }

    let (earlier, rest) = split_earlier(dropped);
    let results: HashMap<&str, &str> = rest
        .iter()
        .filter(|m| m.role == "tool")
        .filter_map(|m| Some((m.tool_call_id.as_deref()?, m.content.as_deref().unwrap_or(""))))
        .collect();

    let (mut edited, mut edited_seen) = (Vec::new(), HashSet::new());
    let (mut read, mut read_seen) = (Vec::new(), HashSet::new());
    let mut commands: Vec<(String, String)> = Vec::new();

    for m in rest.iter().filter(|m| m.role == "assistant") {
        for call in &m.tool_calls {
            let Ok(Value::Object(args)) = serde_json::from_str::<Value>(&call.function.arguments) else {
                continue;
            };
            let result = results.get(call.id.as_str()).copied();
            let failed = result.is_some_and(|r| r.starts_with("Error:"));

            if let Some(cmd) = args.get("command").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                commands.push((one_line(cmd, MAX_CMD_CHARS), command_status(result)));
                continue;
            }
            let Some(path) = args.get("path").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) else {
                continue;
            };
            let is_write = WRITE_KEYS.iter().any(|k| args.contains_key(*k));
            if is_write {
                if !failed && edited_seen.insert(path.to_string()) {
                    edited.push(path.to_string());
                }
            } else if !args.contains_key("pattern") && !failed && read_seen.insert(path.to_string()) {
                read.push(path.to_string());
            }
        }
    }

    let plan = last_plan_text(rest);

    let mut out = String::from(HEADER);
    append_list(&mut out, "Files edited", tail_slice(&edited, MAX_FILES), max_chars);
    append_commands(&mut out, tail_slice(&commands, MAX_COMMANDS), max_chars);
    if let Some(plan) = plan {
        append_text_section(&mut out, "Last plan / note", &plan, MAX_PLAN_CHARS, max_chars);
    }
    append_list(&mut out, "Files read", tail_slice(&read, MAX_FILES), max_chars);
    if let Some(prev) = earlier.filter(|s| !s.is_empty()) {
        append_text_section(&mut out, "Earlier summary", prev, max_chars / 2, max_chars);
    }
    if out.len() > max_chars {
        return head(&out, max_chars).trim_end().to_string();
    }
    out
}

fn split_earlier(dropped: &[Message]) -> (Option<&str>, &[Message]) {
    let Some(first) = dropped.first().filter(|m| is_summary(m)) else {
        return (None, dropped);
    };
    let earlier = strip_summary_body(first);
    let skip = if dropped.get(1).is_some_and(|m| m.role == "assistant" && m.content.as_deref() == Some(FILLER)) {
        2
    } else {
        1
    };
    (earlier, dropped.get(skip..).unwrap_or(&[]))
}

fn tail_slice<T>(items: &[T], max: usize) -> &[T] {
    items.get(items.len().saturating_sub(max)..).unwrap_or(items)
}

fn one_line(s: &str, max: usize) -> String {
    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate(&collapsed, max)
}

fn command_status(result: Option<&str>) -> String {
    let Some(out) = result else {
        return "no result".into();
    };
    if out.starts_with(ELIDED) {
        return if out.contains("began: \"Error:") { "error (elided)" } else { "ok (elided)" }.into();
    }
    if !out.starts_with("Error:") {
        return "exit 0".into();
    }
    if let Some(code) = parse_exit_code(out) {
        return format!("exit {code}");
    }
    if out.contains("[timed out") {
        return "timeout".into();
    }
    if out.contains("[interrupted") {
        return "interrupted".into();
    }
    if out.contains("[killed by signal]") {
        return "signal".into();
    }
    "error".into()
}

fn parse_exit_code(out: &str) -> Option<i32> {
    let rest = out.rsplit_once("[exit ")?.1;
    let digits = rest.split_once(']')?.0;
    digits.trim().parse::<i32>().ok()
}

fn looks_like_plan(text: &str) -> bool {
    text.lines().any(|line| {
        let t = line.trim_start();
        t.starts_with("- [ ]") || t.starts_with("- [x]") || t.starts_with("* [ ]") || t.starts_with("* [x]")
    }) || {
        let lower = text.to_ascii_lowercase();
        ["plan", "todo", "next step", "remaining", "checklist"].iter().any(|k| lower.contains(k))
    }
}

fn last_plan_text(rest: &[Message]) -> Option<String> {
    let texts = || {
        rest.iter()
            .rev()
            .filter(|m| m.role == "assistant")
            .filter_map(|m| m.content.as_deref())
            .map(str::trim)
            .filter(|t| !t.is_empty() && *t != FILLER)
    };
    texts().find(|t| looks_like_plan(t)).or_else(|| texts().next()).map(String::from)
}

fn append_list(out: &mut String, heading: &str, items: &[String], max_chars: usize) {
    if items.is_empty() {
        return;
    }
    let header = format!("\n\n## {heading}");
    if out.len() + header.len() >= max_chars {
        return;
    }
    out.push_str(&header);
    for item in items {
        let line = format!("\n- {item}");
        if out.len() + line.len() > max_chars {
            break;
        }
        out.push_str(&line);
    }
}

fn append_commands(out: &mut String, commands: &[(String, String)], max_chars: usize) {
    if commands.is_empty() {
        return;
    }
    let header = "\n\n## Commands run";
    if out.len() + header.len() >= max_chars {
        return;
    }
    out.push_str(header);
    for (cmd, status) in commands {
        let mut line = String::new();
        let _ = write!(line, "\n- `{cmd}` ({status})");
        if out.len() + line.len() > max_chars {
            break;
        }
        out.push_str(&line);
    }
}

fn append_text_section(out: &mut String, heading: &str, text: &str, section_cap: usize, max_chars: usize) {
    let header = format!("\n\n## {heading}\n");
    let room = max_chars.saturating_sub(out.len() + header.len()).min(section_cap);
    if room < 32 {
        return;
    }
    out.push_str(&header);
    out.push_str(&truncate(text.trim(), room));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compact::summary::summary_message;
    use crate::llm::{FunctionCall, ToolCall};

    fn tool_call(id: &str, name: &str, args: &str) -> ToolCall {
        ToolCall {
            id: id.into(),
            kind: "function".into(),
            function: FunctionCall { name: name.into(), arguments: args.into() },
            extra_content: None,
        }
    }

    fn assistant(text: &str, calls: Vec<ToolCall>) -> Message {
        Message {
            content: (!text.is_empty()).then(|| text.into()),
            tool_calls: calls,
            ..Message::text("assistant", "")
        }
    }

    #[test]
    fn render_extracts_edited_read_commands_plan_and_earlier_summary() {
        let earlier = Message::user(summary_message("## Goal\nEarlier work done.", Some("original prompt")));
        let dropped = vec![
            earlier,
            Message::text("assistant", FILLER),
            assistant(
                "Plan:\n- [x] inspect config\n- [ ] fix compaction",
                vec![
                    tool_call("c1", "read", r#"{"path":"src/lib.rs"}"#),
                    tool_call("c2", "grep", r#"{"pattern":"TODO","path":"src"}"#),
                    tool_call("c3", "edit", r#"{"path":"src/lib.rs","old_string":"a","new_string":"b"}"#),
                    tool_call("c4", "write", r#"{"path":"src/bad.rs","content":"x"}"#),
                    tool_call("c5", "bash", r#"{"command":"cargo test\n--lib"}"#),
                    tool_call("c6", "bash", r#"{"command":"cargo clippy"}"#),
                ],
            ),
            Message::tool("c1", "fn main() {}"),
            Message::tool("c2", "src/lib.rs:1:TODO"),
            Message::tool("c3", "edited"),
            Message::tool("c4", "Error: permission denied"),
            Message::tool("c5", "ok"),
            Message::tool("c6", "Error: warning\n[exit 101]"),
            assistant("Running the next check.", vec![]),
        ];

        let out = render(&dropped, 4000);
        assert!(out.starts_with(HEADER), "{out}");
        assert!(out.contains("## Files edited\n- src/lib.rs"), "{out}");
        assert!(!out.contains("src/bad.rs"), "failed writes are omitted: {out}");
        assert!(out.contains("## Files read\n- src/lib.rs"), "{out}");
        assert!(!out.contains("- src\n"), "grep/glob pattern searches are not listed as file reads: {out}");
        assert!(out.contains("`cargo test --lib` (exit 0)"), "{out}");
        assert!(out.contains("`cargo clippy` (exit 101)"), "{out}");
        assert!(out.contains("## Last plan / note\nPlan:\n- [x] inspect config\n- [ ] fix compaction"), "{out}");
        assert!(out.contains("## Earlier summary\n## Goal\nEarlier work done."), "{out}");
        assert!(!out.contains("original prompt"), "pinned request is not duplicated inside earlier summary: {out}");
    }

    #[test]
    fn render_respects_max_chars_on_multibyte_utf8() {
        let mut dropped = vec![];
        for i in 0..20 {
            let id = format!("c{i}");
            dropped.push(assistant(
                &"é".repeat(500),
                vec![tool_call(&id, "bash", &format!(r#"{{"command":"echo {}"}}"#, "中".repeat(50)))],
            ));
            dropped.push(Message::tool(&id, "ok"));
        }
        for cap in [0, 32, 120, 400, 1000] {
            let out = render(&dropped, cap);
            if cap >= HEADER.len() {
                assert!(out.len() <= cap, "cap={cap}, len={}", out.len());
            } else {
                assert_eq!(out, MINIMAL);
            }
        }
    }

    #[test]
    fn cut_reaches_target_and_keeps_pinned_request() {
        let mut msgs = vec![Message::system("sys"), Message::user("the task")];
        for i in 0..8 {
            let id = format!("c{i}");
            msgs.push(assistant(
                &"a".repeat(400),
                vec![tool_call(&id, "write", &format!(r#"{{"path":"f{i}.rs","content":"x"}}"#))],
            ));
            msgs.push(Message::tool(&id, "ok"));
        }
        let size = |m: &[Message]| m.iter().filter_map(|x| x.content.as_deref()).map(|c| c.len() as u64 + 20).sum();
        let budget = 2500;
        let policy = CompactionConfig::default();
        let c = cut(&msgs, &[], &size, budget, &policy, 1.0).expect("a fallback cut");
        let after_msgs = apply(msgs, &c);
        let after = size(&after_msgs);
        assert!(after <= (policy.target as f64 * budget as f64) as u64, "after={after}");
        let head = after_msgs[1].content.as_deref().unwrap();
        assert!(head.contains("## Files edited"), "{head}");
        assert!(head.ends_with("the task"), "pinned request kept verbatim: {head}");
    }
}
