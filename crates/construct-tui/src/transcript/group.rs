//! Wave capsules: collapse contiguous settled routine tool calls (`read`,
//! `grep`, `glob`, passing `bash`, web, history, skills, etc.)—including any
//! settled `✻ thought` reasoning blocks interleaved between steps—into a single
//! summary row while keeping edits (`+N −M`), errors (`✗`), running calls,
//! parent-with-children blocks, and user-pinned calls broken out.

use super::{Block, Kind, Status};
use crate::text::fit;
use crate::theme;
use construct_core::tools::{OutputKind, ToolKind};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use std::collections::HashSet;
use unicode_width::UnicodeWidthStr;

/// Max status dots drawn inline before showing a `+N` overflow count.
const MAX_DOTS: usize = 16;

/// One displayable unit of the transcript after wave-capsule grouping.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum DisplayUnit {
    /// A single standalone block (prose, edit, error, pinned, lone tool, etc.).
    Single(usize),
    /// A capsule summarizing 2+ routine tool calls (`folded` may also absorb
    /// settled `Kind::Reasoning` blocks interleaved between steps; `running`
    /// holds in-flight routine tools rendered live underneath).
    Capsule {
        /// First block index in the capsule; stable key for `Motion`.
        anchor: usize,
        /// All settled blocks (routine tools + interleaved reasoning) folded in.
        folded: Vec<usize>,
        /// In-flight routine tool calls in the same run, rendered live below.
        running: Vec<usize>,
    },
}

/// Whether block `b` at index `idx` is a settled routine tool that can fold.
pub(super) fn is_foldable_tool(b: &Block, idx: usize, expand: bool, pinned: &HashSet<usize>) -> bool {
    !expand
        && !pinned.contains(&idx)
        && b.kind == Kind::Tool
        && b.status == Status::Ok
        && b.tool_kind != ToolKind::Edit
        && b.out != OutputKind::Diff
        && b.children.is_empty()
        && b.picture.is_none()
}

/// Whether block `b` at index `idx` is a settled reasoning block (or a blank
/// whitespace-only assistant delta emitted before a tool call) that may be
/// absorbed into a surrounding multi-tool capsule so thinking steps between
/// tool calls don't break grouping.
fn is_foldable_bridge(b: &Block, idx: usize, expand: bool, pinned: &HashSet<usize>) -> bool {
    !expand
        && !pinned.contains(&idx)
        && ((b.kind == Kind::Reasoning && b.status == Status::Ok)
            || (b.kind == Kind::Assistant && b.text.trim().is_empty()))
}

/// Whether block `b` is an in-flight routine tool sitting at the tail of an
/// active capsule run (rendered live below the capsule until it settles/fails).
pub(super) fn is_foldable_running(b: &Block, idx: usize, expand: bool, pinned: &HashSet<usize>) -> bool {
    !expand
        && !pinned.contains(&idx)
        && b.kind == Kind::Tool
        && b.status == Status::Running
        && b.tool_kind != ToolKind::Edit
        && b.children.is_empty()
}

/// Partition `blocks` into standalone blocks and folded wave capsules.
/// A lone routine tool stays `Single` so single-tool turns keep their direct
/// header and preview; 2+ routine tools (even when separated by settled
/// `Kind::Reasoning` steps) fold into a `Capsule`.
pub(super) fn partition_display(blocks: &[Block], expand: bool, pinned: &HashSet<usize>) -> Vec<DisplayUnit> {
    let mut out = Vec::with_capacity(blocks.len());
    let mut i = 0;
    while i < blocks.len() {
        let can_start =
            is_foldable_tool(&blocks[i], i, expand, pinned) || is_foldable_bridge(&blocks[i], i, expand, pinned);
        if !can_start {
            out.push(DisplayUnit::Single(i));
            i += 1;
            continue;
        }
        let start = i;
        let mut folded = Vec::new();
        let mut running = Vec::new();
        let mut settled_tools = 0usize;
        while i < blocks.len() {
            if is_foldable_tool(&blocks[i], i, expand, pinned) {
                folded.push(i);
                settled_tools += 1;
                i += 1;
            } else if is_foldable_bridge(&blocks[i], i, expand, pinned) {
                folded.push(i);
                i += 1;
            } else if is_foldable_running(&blocks[i], i, expand, pinned) {
                running.push(i);
                i += 1;
            } else {
                break;
            }
        }
        let total_tools = settled_tools + running.len();
        if settled_tools >= 1 && total_tools >= 2 {
            out.push(DisplayUnit::Capsule { anchor: start, folded, running });
        } else {
            for idx in start..i {
                out.push(DisplayUnit::Single(idx));
            }
        }
    }
    out
}

/// Find the anchor block index of the capsule containing `block_idx`, if any,
/// along with how many tool blocks are currently folded in it.
pub(super) fn capsule_of(
    blocks: &[Block],
    block_idx: usize,
    expand: bool,
    pinned: &HashSet<usize>,
) -> Option<(usize, usize)> {
    for unit in partition_display(blocks, expand, pinned) {
        if let DisplayUnit::Capsule { anchor, folded, running } = unit
            && (folded.contains(&block_idx) || running.contains(&block_idx))
        {
            let tool_count = folded.iter().filter(|&&idx| blocks[idx].kind == Kind::Tool).count();
            return Some((anchor, tool_count));
        }
    }
    None
}

/// Render the 1-line wave capsule header for `folded` (settled tools +
/// absorbed reasoning) and `running` (in-flight tools).
pub(super) fn render_capsule(
    blocks: &[Block],
    folded: &[usize],
    running: &[usize],
    width: usize,
    phase: f32,
) -> Line<'static> {
    let busy = !running.is_empty();
    let (icon, icon_color) = if busy { (theme::spinner(phase), theme::YELLOW) } else { ("✓", theme::GREEN) };

    // Count tool names in order of first appearance; count absorbed reasoning separately.
    let mut counts: Vec<(&str, usize)> = Vec::new();
    let mut done_tools = 0usize;
    let mut thoughts = 0usize;
    let mut total_ms: u64 = 0;
    for &idx in folded.iter().chain(running.iter()) {
        let b = &blocks[idx];
        let elapsed = if b.status == Status::Running { b.started.elapsed().as_millis() as u64 } else { b.ms };
        total_ms = total_ms.saturating_add(elapsed);
        if b.kind == Kind::Reasoning {
            thoughts += 1;
            continue;
        }
        if b.kind != Kind::Tool {
            continue;
        }
        if b.status != Status::Running {
            done_tools += 1;
        }
        let name = b.title.as_str();
        if let Some((_, c)) = counts.iter_mut().find(|(n, _)| *n == name) {
            *c += 1;
        } else {
            counts.push((name, 1));
        }
    }

    let summary = counts.iter().map(|(n, c)| format!("{c} {n}")).collect::<Vec<_>>().join(" · ");
    let thought_tag = match thoughts {
        0 => String::new(),
        1 => " · 1 thought".into(),
        n => format!(" · {n} thoughts"),
    };
    let time = if total_ms >= 1000 { format!(" {:.1}s", total_ms as f32 / 1000.0) } else { format!(" {total_ms}ms") };
    let hint = " (ctrl+o)";

    let total_calls = done_tools + running.len();
    let shown_dots = total_calls.min(MAX_DOTS);
    let extra_dots = total_calls.saturating_sub(MAX_DOTS);
    let extra_label = if extra_dots > 0 { format!("+{extra_dots}") } else { String::new() };
    let dots_w = 2 + shown_dots + extra_label.width();

    let fixed_w = 6 + time.width(); // "  ▸ ✓ " + time
    let show_thoughts =
        !thought_tag.is_empty() && width >= fixed_w + summary.width() + thought_tag.width() + dots_w + 2;
    let thought_w = if show_thoughts { thought_tag.width() } else { 0 };
    let show_hint = width >= fixed_w + summary.width() + thought_w + dots_w + hint.width() + 2;
    let show_dots = width >= fixed_w + 10 + dots_w;
    let room = width
        .saturating_sub(fixed_w)
        .saturating_sub(thought_w)
        .saturating_sub(if show_dots { dots_w } else { 0 })
        .saturating_sub(if show_hint { hint.width() } else { 0 });

    let mut spans = vec![
        Span::styled("  ▸ ", theme::dim()),
        Span::styled(format!("{icon} "), Style::new().fg(icon_color)),
        Span::styled(fit(&summary, room), Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD)),
    ];
    if show_thoughts {
        spans.push(Span::styled(thought_tag, theme::faint()));
    }
    if show_dots {
        spans.push(Span::raw("  "));
        let done_shown = done_tools.min(shown_dots);
        let run_shown = shown_dots.saturating_sub(done_shown);
        if done_shown > 0 {
            spans.push(Span::styled("•".repeat(done_shown), Style::new().fg(theme::GREEN)));
        }
        if run_shown > 0 {
            spans.push(Span::styled("◐".repeat(run_shown), Style::new().fg(theme::YELLOW)));
        }
        if !extra_label.is_empty() {
            spans.push(Span::styled(extra_label, theme::faint()));
        }
    }
    spans.push(Span::styled(time, theme::faint()));
    if show_hint {
        spans.push(Span::styled(hint, theme::faint()));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use construct_core::tools::OutputKind;

    fn tool(name: &str, tool_kind: ToolKind, status: Status) -> Block {
        let mut b = Block::tool("id".into(), name.into(), "arg".into(), String::new(), 0, tool_kind);
        b.status = status;
        b.ms = 12;
        if tool_kind == ToolKind::Edit {
            b.out = OutputKind::Diff;
        }
        b
    }

    fn thought(status: Status) -> Block {
        let mut b = Block::new(Kind::Reasoning, "thinking...");
        b.status = status;
        b.ms = 100;
        b
    }

    #[test]
    fn lone_routine_tool_stays_single() {
        let blocks = vec![thought(Status::Ok), tool("read", ToolKind::Read, Status::Ok)];
        let units = partition_display(&blocks, false, &HashSet::new());
        assert_eq!(units, vec![DisplayUnit::Single(0), DisplayUnit::Single(1)]);
    }

    #[test]
    fn reasoning_between_tool_steps_still_folds_into_one_capsule() {
        let blocks = vec![
            thought(Status::Ok),
            tool("read", ToolKind::Read, Status::Ok),
            thought(Status::Ok),
            tool("grep", ToolKind::Search, Status::Ok),
            thought(Status::Ok),
            tool("bash", ToolKind::Execute, Status::Ok),
        ];
        let units = partition_display(&blocks, false, &HashSet::new());
        assert_eq!(units, vec![DisplayUnit::Capsule { anchor: 0, folded: vec![0, 1, 2, 3, 4, 5], running: vec![] }]);
        let line = render_capsule(&blocks, &[0, 1, 2, 3, 4, 5], &[], 100, 0.0);
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.contains("1 read · 1 grep · 1 bash"), "{text}");
        assert!(text.contains("3 thoughts"), "{text}");
        assert!(text.contains("•••"), "{text}");
    }

    #[test]
    fn consecutive_routine_tools_fold_around_edits_and_errors() {
        let blocks = vec![
            tool("read", ToolKind::Read, Status::Ok),
            tool("grep", ToolKind::Search, Status::Ok),
            tool("edit", ToolKind::Edit, Status::Ok),
            tool("read", ToolKind::Read, Status::Ok),
            tool("bash", ToolKind::Execute, Status::Err),
            tool("read", ToolKind::Read, Status::Ok),
            tool("glob", ToolKind::Search, Status::Ok),
        ];
        let units = partition_display(&blocks, false, &HashSet::new());
        assert_eq!(
            units,
            vec![
                DisplayUnit::Capsule { anchor: 0, folded: vec![0, 1], running: vec![] },
                DisplayUnit::Single(2),
                DisplayUnit::Single(3),
                DisplayUnit::Single(4),
                DisplayUnit::Capsule { anchor: 5, folded: vec![5, 6], running: vec![] },
            ]
        );
    }

    #[test]
    fn pinned_call_breaks_out_of_capsule() {
        let blocks = vec![
            tool("read", ToolKind::Read, Status::Ok),
            tool("grep", ToolKind::Search, Status::Ok),
            tool("glob", ToolKind::Search, Status::Ok),
        ];
        let pinned = HashSet::from([1]);
        let units = partition_display(&blocks, false, &pinned);
        assert_eq!(units, vec![DisplayUnit::Single(0), DisplayUnit::Single(1), DisplayUnit::Single(2)]);
    }

    #[test]
    fn global_expand_disables_capsules() {
        let blocks = vec![tool("read", ToolKind::Read, Status::Ok), tool("grep", ToolKind::Search, Status::Ok)];
        let units = partition_display(&blocks, true, &HashSet::new());
        assert_eq!(units, vec![DisplayUnit::Single(0), DisplayUnit::Single(1)]);
    }

    #[test]
    fn capsule_line_summarizes_counts_dots_and_duration() {
        let blocks = vec![
            tool("read", ToolKind::Read, Status::Ok),
            tool("read", ToolKind::Read, Status::Ok),
            tool("grep", ToolKind::Search, Status::Ok),
        ];
        let line = render_capsule(&blocks, &[0, 1, 2], &[], 100, 0.0);
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.contains("2 read · 1 grep"), "{text}");
        assert!(text.contains("•••"), "{text}");
        assert!(text.contains("36ms"), "{text}");
        assert!(text.contains("(ctrl+o)"), "{text}");
    }
}
