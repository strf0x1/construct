//! Rendering a `Kind::Tool` transcript block: header (with ticking `+N −M`
//! diff counters on `edit`), live streaming output tail whose lines arrive
//! bright and fade darker as newer lines scroll them up, smooth collapse from
//! a live tail down to a compact preview on completion, and expanded output.

use super::{Block, Status};
use crate::motion::INK;
use crate::text::fit;
use crate::theme;
use construct_core::config::ReasoningMode;
use construct_core::tools::OutputKind;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use std::time::Instant;
use unicode_width::UnicodeWidthStr;

/// Live rolling tail lines shown while a command is running.
pub(super) const LIVE_TAIL: usize = 5;
/// Settled compact preview lines for a command that streamed live output.
const SETTLED_LIVE: usize = 2;

/// The argument a tool's display hints name, or the raw arguments.
pub(super) fn primary_arg(key: &str, args: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(args).unwrap_or_default();
    let s = match v.get(key) {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
        None => args.to_string(),
    };
    let s = s.replace('\n', " ⏎ ");
    construct_core::text::truncate(&s, 200)
}

/// Per-frame parameters for rendering one transcript block.
#[derive(Clone, Copy)]
pub(super) struct RenderCtx {
    pub(super) width: usize,
    pub(super) phase: f32,
    pub(super) expand: bool,
    pub(super) pinned: bool,
    pub(super) motion_on: bool,
    pub(super) diff_k: f32,
    pub(super) collapse: Option<usize>,
    pub(super) cell: Option<crate::picture::Cell>,
    /// How reasoning blocks present themselves (#522).
    pub(super) reasoning: ReasoningMode,
}

impl Status {
    pub(super) fn is_failed(self) -> bool {
        matches!(self, Self::Err | Self::Exit(_))
    }
}

impl Block {
    pub(super) fn attach_diff(&mut self, data: Option<&serde_json::Value>) {
        let preview =
            data.and_then(|d| serde_json::from_value::<construct_core::tools::edit::DiffPreview>(d.clone()).ok());
        self.changes = Some(if let Some(preview) = preview {
            let summary = self.text.lines().next().unwrap_or_default();
            self.text = format!("{summary}\n{}", preview.diff_preview);
            (preview.added, preview.removed)
        } else {
            count_diff(&self.text)
        });
    }

    pub(super) fn push_live(&mut self, chunk: &str) {
        let now = Instant::now();
        for ch in chunk.chars() {
            match ch {
                '\n' => {
                    let line = std::mem::take(&mut self.partial);
                    self.live.push((line, now));
                    if self.live.len() > 32 {
                        let drop = self.live.len() - 32;
                        self.live.drain(..drop);
                    }
                }
                '\r' => self.partial.clear(),
                c => self.partial.push(c),
            }
        }
        self.version += 1;
    }

    pub(super) fn finish_tool(&mut self, status: Status, output: String, ms: u64, kind: OutputKind) -> Option<usize> {
        let live_count = self.live.len() + usize::from(!self.partial.is_empty());
        let from_live = (live_count > 0).then(|| live_count.min(LIVE_TAIL));
        self.had_live = live_count > 0;
        self.live.clear();
        self.partial.clear();
        self.status = status;
        self.text = output;
        self.ms = ms;
        self.out = kind;
        self.version += 1;
        from_live
    }

    /// Render this tool block with `ctx`. `ctx.diff_k` is the 0..1 tick-up progress
    /// for `+N −M` counters; `ctx.collapse` is the current collapsing row count
    /// (`Some(n)` while a live tail or temporary diff preview folds up).
    pub(super) fn render_tool(&self, ctx: RenderCtx) -> Vec<Line<'static>> {
        let RenderCtx { width: w, phase, expand, pinned, motion_on, diff_k, collapse, .. } = ctx;
        let show_expand = expand || pinned;
        let show_pin = pinned && !expand;
        let mut out = Vec::new();
        let (icon, color) = match self.status {
            Status::Running => (theme::spinner(phase).to_string(), theme::YELLOW),
            Status::Ok => ("✓".into(), theme::GREEN),
            Status::Exit(_) => ("✗".into(), theme::YELLOW),
            Status::Err => ("✗".into(), theme::RED),
        };
        let exit_tag = match self.status {
            Status::Exit(c) => format!(" exit {c}"),
            _ => String::new(),
        };
        let diff_counts = self.changes;
        let diff_spans = diff_counts.map(|(added, removed)| {
            let p = (added as f32 * diff_k).round() as usize;
            let m = (removed as f32 * diff_k).round() as usize;
            (format!(" +{p}"), format!(" −{m}"))
        });
        let time = match self.status {
            Status::Running => format!(" {:.1}s", self.started.elapsed().as_secs_f32()),
            _ if self.ms >= 1000 => format!(" {:.1}s", self.ms as f32 / 1000.0),
            _ => format!(" {}ms", self.ms),
        };
        let pin_tag = if diff_counts.is_some() {
            if show_expand { " ▾" } else { " ▸" }
        } else if show_pin {
            " ◈"
        } else {
            ""
        };
        let diff_w = diff_spans.as_ref().map_or(0, |(p, m)| p.width() + m.width());
        let room =
            w.saturating_sub(5 + self.title.width() + diff_w + exit_tag.width() + time.width() + pin_tag.width());
        let mut head = vec![
            Span::styled(format!("  {icon} "), Style::new().fg(color)),
            Span::styled(self.title.clone(), Style::new().fg(theme::ACCENT).add_modifier(Modifier::BOLD)),
            Span::raw(" "),
            Span::styled(
                fit(&self.detail, room),
                if diff_counts.is_some() { Style::new().fg(theme::SOFT) } else { theme::dim() },
            ),
        ];
        if let Some((p, m)) = diff_spans {
            head.push(Span::styled(p, Style::new().fg(theme::GREEN)));
            head.push(Span::styled(m, Style::new().fg(theme::RED)));
        }
        if !exit_tag.is_empty() {
            head.push(Span::styled(exit_tag, Style::new().fg(theme::YELLOW)));
        }
        head.push(Span::styled(time, theme::faint()));
        if !pin_tag.is_empty() {
            head.push(Span::styled(pin_tag, Style::new().fg(theme::ACCENT2)));
        }
        out.push(Line::from(head));
        self.render_children(w, phase, show_expand, &mut out);

        if self.status == Status::Running {
            self.render_live(w, motion_on, &mut out);
            return out;
        }
        if self.text.is_empty() {
            return out;
        }
        match self.out {
            OutputKind::Tail => self.render_tail(w, show_expand, collapse, &mut out),
            OutputKind::Diff if self.status == Status::Err => self.render_plain(w, show_expand, &mut out),
            OutputKind::Diff if show_expand || collapse.is_some() => {
                out.extend(super::diff::render(&self.text, &self.detail, w, true, collapse.unwrap_or(usize::MAX)));
            }
            OutputKind::Diff => {}
            OutputKind::Plain => self.render_plain(w, show_expand, &mut out),
        }
        out
    }

    /// Settled body line target for a finished `Tail` block (used to drive collapse).
    pub(super) fn settled_tail_rows(&self, expand: bool) -> usize {
        if expand {
            60
        } else if matches!(self.status, Status::Err | Status::Exit(_)) {
            4
        } else if self.had_live {
            SETTLED_LIVE
        } else {
            self.preview
        }
    }

    fn render_live(&self, w: usize, motion_on: bool, out: &mut Vec<Line<'static>>) {
        let mut recent: Vec<(&str, Instant)> = self.live.iter().map(|(s, t)| (s.as_str(), *t)).collect();
        if !self.partial.is_empty() {
            recent.push((self.partial.as_str(), Instant::now()));
        }
        if recent.is_empty() {
            return;
        }
        let skip = recent.len().saturating_sub(LIVE_TAIL);
        let shown = &recent[skip..];
        let n = shown.len();
        for (idx, (line, arrived)) in shown.iter().enumerate() {
            let (gutter_style, text_style) = if motion_on {
                let age = arrived.elapsed().as_secs_f32();
                let rank = (n - 1 - idx) as f32;
                let cool = (age / 0.85).max(rank * 0.24).clamp(0.0, 1.0);
                let g = if idx + 1 == n {
                    Style::new().fg(theme::lerp(theme::YELLOW, theme::FAINT, (age / 0.5).clamp(0.0, 1.0)))
                } else {
                    theme::faint()
                };
                (g, Style::new().fg(theme::lerp(INK, theme::FAINT, cool)))
            } else {
                (theme::faint(), theme::faint())
            };
            out.push(Line::from(vec![
                Span::styled("    │ ", gutter_style),
                Span::styled(fit(&line.replace('\t', "  "), w.saturating_sub(6)), text_style),
            ]));
        }
    }

    fn render_tail(&self, w: usize, expand: bool, collapse: Option<usize>, out: &mut Vec<Line<'static>>) {
        let all: Vec<&str> = self.text.lines().collect();
        let settled = self.settled_tail_rows(expand);
        let collapsing = !expand && collapse.is_some_and(|n| n > settled);
        let max = if collapsing { collapse.unwrap_or(settled) } else { settled };
        let take = all.len().min(max);
        let start = all.len().saturating_sub(take);
        for l in &all[start..] {
            let style = if self.status == Status::Err {
                Style::new().fg(theme::RED)
            } else if matches!(self.status, Status::Exit(_)) {
                theme::dim()
            } else if l.trim_start().starts_with("test result: ok") {
                Style::new().fg(theme::GREEN)
            } else {
                theme::faint()
            };
            out.push(Line::from(vec![
                Span::styled("    │ ", theme::faint()),
                Span::styled(fit(&l.replace('\t', "  "), w.saturating_sub(6)), style),
            ]));
        }
        if !collapsing && all.len() > take {
            out.push(Line::from(Span::styled(
                format!("    │ … {} more lines{}", all.len() - take, if expand { "" } else { " (ctrl+o)" }),
                theme::faint(),
            )));
        }
    }

    fn render_plain(&self, w: usize, expand: bool, out: &mut Vec<Line<'static>>) {
        let max = if expand {
            60
        } else if matches!(self.status, Status::Err | Status::Exit(_)) {
            4
        } else {
            self.preview
        };
        let lines: Vec<&str> = self.text.lines().collect();
        for l in lines.iter().take(max) {
            let style = match self.status {
                Status::Err => Style::new().fg(theme::RED),
                Status::Exit(_) => theme::dim(),
                _ => theme::faint(),
            };
            out.push(Line::from(vec![
                Span::styled("    │ ", theme::faint()),
                Span::styled(fit(&l.replace('\t', "  "), w.saturating_sub(6)), style),
            ]));
        }
        if max == 0 && !expand {
            out.push(Line::from(Span::styled(format!("    │ {} lines", lines.len()), theme::faint())));
        } else if lines.len() > max {
            out.push(Line::from(Span::styled(
                format!("    │ … {} more lines{}", lines.len() - max, if expand { "" } else { " (ctrl+o)" }),
                theme::faint(),
            )));
        }
    }
}

/// Added and removed lines in a diff body (skipping the edit summary first line).
fn count_diff(out: &str) -> (usize, usize) {
    let (mut added, mut removed) = (0, 0);
    for l in out.lines().skip(1) {
        if l.starts_with('+') && !l.starts_with("+++") {
            added += 1;
        } else if l.starts_with('-') && !l.starts_with("---") {
            removed += 1;
        }
    }
    (added, removed)
}

#[cfg(test)]
mod tests {
    use super::super::Kind;
    use super::*;

    #[test]
    fn live_tail_fades_older_lines_darker_than_newest() {
        let mut b = Block::new(Kind::Tool, "");
        b.title = "bash".into();
        b.status = Status::Running;
        let now = Instant::now();
        b.live = vec![("line 1".into(), now), ("line 2".into(), now), ("line 3".into(), now)];
        let rendered = b.render_tool(RenderCtx {
            width: 80,
            phase: 0.0,
            expand: false,
            pinned: false,
            motion_on: true,
            diff_k: 1.0,
            collapse: None,
            cell: None,
            reasoning: ReasoningMode::Summary,
        });
        assert_eq!(rendered.len(), 4, "header + 3 live lines");
        let top_fg = rendered[1].spans[1].style.fg;
        let bot_fg = rendered[3].spans[1].style.fg;
        assert_ne!(top_fg, bot_fg, "upper lines are darker than the newest bottom line");
    }

    #[test]
    fn edit_header_counts_added_and_removed_lines() {
        let mut b = Block::new(Kind::Tool, "edited a.rs\n context\n-old\n+new1\n+new2");
        b.title = "edit".into();
        b.detail = "a.rs".into();
        b.out = OutputKind::Diff;
        b.attach_diff(None);
        let rendered = b.render_tool(RenderCtx {
            width: 80,
            phase: 0.0,
            expand: false,
            pinned: false,
            motion_on: false,
            diff_k: 1.0,
            collapse: None,
            cell: None,
            reasoning: ReasoningMode::Summary,
        });
        let head: String = rendered[0].spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(head.contains("+2") && head.contains("−1"), "header has diff counts: {head:?}");
    }

    #[test]
    fn non_zero_exit_renders_amber_tag_and_dim_body_unlike_red_errors() {
        let rctx = RenderCtx {
            width: 80,
            phase: 0.0,
            expand: false,
            pinned: false,
            motion_on: false,
            diff_k: 1.0,
            collapse: None,
            cell: None,
            reasoning: ReasoningMode::Summary,
        };
        let mut exit_block = Block::new(Kind::Tool, "Error: /opt/homebrew/bin/zig\n\n[exit 1]");
        exit_block.title = "bash".into();
        exit_block.detail = "which zig cargo-zigbuild".into();
        exit_block.status = Status::Exit(1);
        exit_block.out = OutputKind::Tail;
        let lines = exit_block.render_tool(rctx);
        let head: String = lines[0].spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(head.contains("✗") && head.contains("exit 1"), "expected amber exit tag: {head:?}");
        assert_eq!(lines[0].spans[0].style.fg, Some(theme::YELLOW));
        assert_eq!(lines[1].spans[1].style.fg, Some(theme::DIM));

        let mut err_block = Block::new(Kind::Tool, "Error: blocked by the sandbox");
        err_block.title = "read".into();
        err_block.detail = "~/.construct".into();
        err_block.status = Status::Err;
        err_block.out = OutputKind::Plain;
        let err_lines = err_block.render_tool(rctx);
        let err_head: String = err_lines[0].spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(!err_head.contains("exit "), "errors must not show an exit tag: {err_head:?}");
        assert_eq!(err_lines[0].spans[0].style.fg, Some(theme::RED));
        assert_eq!(err_lines[1].spans[1].style.fg, Some(theme::RED));
    }
}
