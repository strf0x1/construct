//! Folding live agent events and replaying durable journal entries into
//! [`Transcript`] blocks.

use super::{Block, Item, Kind, Status, Transcript, group, tool};
use crate::motion::Motion;
use crate::theme;
use construct_core::agent::Event;
use construct_core::jobs::Status as JobStatus;
use construct_core::journal::Entry as JournalEntry;
use construct_core::tools::{Catalog, OutputKind, ToolKind};
use std::collections::BTreeSet;

/// Fallback tool kind when no catalog is available (e.g. unit tests or replay
/// before catalog initialization).
fn infer_tool_kind(name: &str) -> ToolKind {
    match name {
        "edit" | "write" | "skill_manage" => ToolKind::Edit,
        "read" | "recall_result" | "skill" => ToolKind::Read,
        "grep" | "glob" | "web_search" | "journal_query" => ToolKind::Search,
        "bash" | "shell" => ToolKind::Execute,
        "web_fetch" => ToolKind::Fetch,
        _ => ToolKind::Other,
    }
}

impl Transcript {
    /// Fold one live agent event into the transcript and notify `motion`.
    /// Returns true if any tool block is still running after this event.
    pub(crate) fn on_event(&mut self, ev: &Event, catalog: Option<&Catalog>, motion: &mut Motion) -> bool {
        match ev {
            Event::Reasoning { text } => match self.blocks.last_mut().filter(|b| b.is_running_reasoning()) {
                Some(b) => b.append_text(text),
                None => {
                    self.push_block(Block::running(Kind::Reasoning, text.as_str()));
                }
            },
            Event::Text { text } => {
                self.close_reasoning();
                let idx = match self.blocks.last_mut().filter(|b| b.kind == Kind::Assistant) {
                    Some(b) => {
                        b.append_text(text);
                        self.blocks.len() - 1
                    }
                    None => self.push_block(Block::running(Kind::Assistant, text.as_str())),
                };
                motion.wrote(idx, text);
            }
            Event::ToolPending { .. } | Event::Error { .. } => self.close_reasoning(),
            Event::ToolStart { id, name, args } => {
                self.close_reasoning();
                let d = catalog.map(|c| c.display(name)).unwrap_or_default();
                let kind = catalog.map(|c| c.kind_of(name)).unwrap_or_else(|| infer_tool_kind(name));
                let detail = tool::primary_arg(d.primary_arg, args);
                self.push_block(Block::tool(id.clone(), name.clone(), detail, args.clone(), d.preview_lines, kind));
            }
            Event::ToolOutput { id, text } => {
                if let Some(b) = self.blocks.iter_mut().rev().find(|b| b.matches_tool(id) && b.is_running_tool()) {
                    b.push_live(text);
                    motion.live_tick();
                }
            }
            Event::ChildToolStart(c) => {
                let detail =
                    tool::primary_arg(catalog.map(|x| x.display(&c.name)).unwrap_or_default().primary_arg, &c.args);
                if let Some(b) = self.blocks.iter_mut().rev().find(|b| b.matches_tool(&c.parent)) {
                    b.start_child(&c.id, &c.name, detail);
                }
            }
            Event::ChildTool(c) => {
                let detail =
                    tool::primary_arg(catalog.map(|x| x.display(&c.name)).unwrap_or_default().primary_arg, &c.args);
                if let Some(b) = self.blocks.iter_mut().rev().find(|b| b.matches_tool(&c.parent)) {
                    b.end_child(&c.id, &c.name, detail, c.ok, c.ms);
                }
            }
            Event::ToolEnd { id, ok, output, ms, kind, data, code, .. } => {
                if let Some(i) = self.blocks.iter().rposition(|b| b.matches_tool(id)) {
                    let status = tool_status(*ok, code.as_deref(), data.as_ref(), output);
                    let block = &mut self.blocks[i];
                    let from_live = block.finish_tool(status, output.clone(), *ms, *kind);
                    if *ok && *kind == OutputKind::Diff {
                        block.attach_diff(data.as_ref());
                    }
                    self.attach_picture(i, data.as_ref());
                    if let Some((anchor, _)) = group::capsule_of(&self.blocks, i, self.expand, &self.pinned) {
                        motion.capsule_pulse(anchor, *ok);
                    } else {
                        motion.tool_done(i, *ok, *kind == OutputKind::Diff, from_live);
                    }
                }
            }
            Event::Compacted { before, after, mode, tokens_before, tokens_after, .. } => {
                let what = if *tokens_before > 0 {
                    format!("{mode}, ~{}k → ~{}k tokens", tokens_before / 1000, tokens_after / 1000)
                } else {
                    format!("{before} → {after} messages")
                };
                let idx =
                    self.push_block(Block::new(Kind::Notice(theme::ACCENT2), format!("◇ compacted history ({what})")));
                motion.compacted(idx);
            }
            Event::TurnEnd { .. } => {
                self.close_reasoning();
                for b in &mut self.blocks {
                    b.settle_running();
                }
                self.blocks.append(&mut self.held);
            }
            Event::JobStart(s) => {
                let label = construct_core::text::truncate(&s.label.replace('\n', " ⏎ "), 80);
                self.push(Item::Aside(theme::FAINT, format!("◆ job {} started · {label}", s.id)));
            }
            Event::JobEnd(j) => {
                let color = match j.status {
                    JobStatus::Completed => theme::GREEN,
                    JobStatus::Failed | JobStatus::Timeout => theme::RED,
                    JobStatus::Cancelled | JobStatus::Running | JobStatus::Interrupted | JobStatus::Waiting => {
                        theme::YELLOW
                    }
                };
                self.push(Item::Aside(
                    color,
                    format!("◆ job {} {} · {:.1}s", j.id, j.status.label(), j.ms as f64 / 1000.0),
                ));
            }
            _ => {}
        }
        self.blocks.iter().any(Block::is_running_tool)
    }

    /// Replace the transcript with replayed journal entries, preserving blocks
    /// created before initialization finished when `keep_initial` is true.
    /// Returns `(prompt_history, jobs_running)`.
    pub(crate) fn replay(
        &mut self,
        entries: &[JournalEntry],
        catalog: Option<&Catalog>,
        keep_initial: bool,
    ) -> (Vec<String>, usize) {
        self.blocks.append(&mut self.held);
        let initial = if keep_initial { std::mem::take(&mut self.blocks) } else { Vec::new() };
        self.blocks.clear();
        self.cache.clear();
        self.pinned.clear();
        self.scroll_by(super::Scroll::Bottom);
        self.last_total = 0;
        self.last_view_end = 0;
        let started: BTreeSet<&str> = entries
            .iter()
            .filter_map(|e| match &e.event {
                Event::ToolStart { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        let mut raw = false;
        let mut history = Vec::new();
        let mut jobs_running = 0usize;
        let mut no_motion = Motion::default();
        for e in entries {
            match &e.event {
                Event::Submitted(construct_core::event::Submission { text, .. }) => {
                    history.push(text.clone());
                    self.push_block(Block::new(Kind::User, text.as_str()));
                    raw = true;
                }
                Event::User { message } => {
                    if !raw {
                        let text = message
                            .content
                            .as_deref()
                            .unwrap_or("")
                            .split("\n\n<system-reminder>")
                            .next()
                            .unwrap_or("")
                            .to_string();
                        history.push(text.clone());
                        self.push_block(Block::new(Kind::User, text));
                    }
                    raw = false;
                }
                Event::Assistant { message } => {
                    if let Some(text) = message.reasoning.as_deref().filter(|s| !s.is_empty()) {
                        self.push_block(Block::new(Kind::Reasoning, text));
                    }
                    if let Some(text) = message.content.as_deref().filter(|s| !s.is_empty()) {
                        self.push_block(Block::new(Kind::Assistant, text));
                    }
                    for call in &message.tool_calls {
                        if !started.contains(call.id.as_str()) {
                            let ev = Event::ToolStart {
                                id: call.id.clone(),
                                name: call.function.name.clone(),
                                args: call.function.arguments.clone(),
                            };
                            self.on_event(&ev, catalog, &mut no_motion);
                        }
                    }
                }
                Event::ToolResult { id, message } => {
                    if let Some(b) = self.blocks.iter_mut().find(|b| b.matches_tool(id) && b.is_running_tool()) {
                        b.finish_history_tool(message.content.clone().unwrap_or_default());
                    }
                }
                Event::Recovered { message } => {
                    self.push_block(Block::new(Kind::Notice(theme::YELLOW), message.as_str()));
                }
                Event::JobStart(_) => {
                    jobs_running += 1;
                    self.on_event(&e.event, catalog, &mut no_motion);
                }
                Event::JobEnd(_) => {
                    jobs_running = jobs_running.saturating_sub(1);
                    self.on_event(&e.event, catalog, &mut no_motion);
                }
                Event::ToolStart { .. } | Event::ChildTool(_) | Event::ToolEnd { .. } | Event::Compacted { .. } => {
                    self.on_event(&e.event, catalog, &mut no_motion);
                }
                _ => {}
            }
        }
        for b in &mut self.blocks {
            b.fail_if_running();
        }
        self.blocks.extend(initial);
        (history, jobs_running)
    }
}

/// Distinguish a plain non-zero shell exit (`code == "exit"` with no sandbox
/// denial) from a real tool/sandbox/timeout failure so routine probe exits
/// render calmly instead of as a wall of red error text.
fn tool_status(ok: bool, code: Option<&str>, data: Option<&serde_json::Value>, output: &str) -> Status {
    if ok {
        return Status::Ok;
    }
    let sandboxed = data.and_then(|d| d.get("sandbox")).is_some() || output.contains("[sandbox:");
    if code == Some("exit")
        && !sandboxed
        && let Some(c) = exit_code(output)
    {
        return Status::Exit(c);
    }
    Status::Err
}

fn exit_code(output: &str) -> Option<i32> {
    output.lines().rev().find_map(|line| line.trim().strip_prefix("[exit ")?.strip_suffix(']')?.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tool_status_distinguishes_plain_shell_exit_from_sandbox_and_other_errors() {
        assert_eq!(tool_status(true, None, None, "ok"), Status::Ok);
        assert_eq!(tool_status(false, Some("exit"), None, "Error: not found\n\n[exit 1]"), Status::Exit(1));
        assert_eq!(tool_status(false, Some("exit"), None, "Error: (no output)\n[exit 2]"), Status::Exit(2));
        // A non-zero exit annotated with a sandbox denial remains a real error.
        assert_eq!(
            tool_status(
                false,
                Some("exit"),
                Some(&json!({ "sandbox": { "from_output": true } })),
                "Error: x\n[exit 1]"
            ),
            Status::Err
        );
        assert_eq!(tool_status(false, Some("exit"), None, "Error: x\n[exit 1]\n[sandbox: blocked]"), Status::Err);
        assert_eq!(tool_status(false, Some("sandbox"), None, "Error: blocked by the sandbox"), Status::Err);
        assert_eq!(tool_status(false, Some("timeout"), None, "Error: [timed out]"), Status::Err);
    }
}
