//! Rendering transcript blocks into styled lines, with per-block caching,
//! viewport slicing and motion row placement tracking.

use super::tool::RenderCtx;
use super::{Block, Kind, Status, Transcript, group};
use crate::motion::{Motion, Place};
use crate::{boxed, help, markdown, theme};
use construct_core::config::ReasoningMode;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

impl Block {
    fn render_lines(&self, ctx: RenderCtx) -> Vec<Line<'static>> {
        let width = ctx.width;
        let mut out: Vec<Line<'static>> = Vec::new();
        let shown_expanded = ctx.expand || ctx.pinned;
        match &self.kind {
            Kind::User => {
                let bar = Span::styled("▌ ", Style::new().fg(theme::ACCENT2));
                for para in self.text.split('\n') {
                    let style = Style::new().add_modifier(Modifier::BOLD);
                    let lines = crate::text::wrap(
                        vec![Span::styled(para.to_string(), style)],
                        width,
                        vec![bar.clone()],
                        vec![bar.clone()],
                    );
                    out.extend(lines);
                }
            }
            Kind::Assistant => {
                let md = markdown::render(&self.text, width.saturating_sub(2));
                for l in md {
                    let mut spans = vec![Span::raw("  ")];
                    spans.extend(l.spans);
                    out.push(Line::from(spans));
                }
            }
            Kind::Reasoning => {
                // #522: the mode decides what a thought shows; pinning or
                // alt+o wins, because the user asked for this one inline.
                let inline = shown_expanded || ctx.reasoning == ReasoningMode::Expanded;
                if ctx.reasoning == ReasoningMode::Hidden && !shown_expanded {
                    // The journal and the ctrl+o inspector still carry it.
                } else if self.status == Status::Running || inline {
                    let st = Style::new().fg(theme::DIM).add_modifier(Modifier::ITALIC);
                    let mut head = vec![Span::styled("  ✻ ", Style::new().fg(theme::ACCENT2))];
                    let label = if self.status == Status::Running { "thinking" } else { "thought" };
                    head.push(Span::styled(label.to_string(), theme::dim()));
                    if self.status == Status::Running {
                        head.push(Span::styled(format!(" {:.1}s", self.started.elapsed().as_secs_f32()), theme::dim()));
                    }
                    if ctx.pinned && !ctx.expand {
                        head.push(Span::styled(" ◈", Style::new().fg(theme::ACCENT2)));
                    }
                    out.push(Line::from(head));
                    // summary streams the indicator alone; preview keeps its
                    // 3-line tail; inline shows the whole thought.
                    let keep = if inline {
                        400
                    } else if ctx.reasoning == ReasoningMode::Summary {
                        0
                    } else {
                        3
                    };
                    if keep > 0 {
                        let text = self.text.trim();
                        let lines: Vec<Line<'static>> = text
                            .split('\n')
                            .flat_map(|p| {
                                crate::text::wrap(
                                    vec![Span::styled(p.to_string(), st)],
                                    width,
                                    vec![Span::raw("    ")],
                                    vec![Span::raw("    ")],
                                )
                            })
                            .collect();
                        let skip = lines.len().saturating_sub(keep);
                        out.extend(lines.into_iter().skip(skip));
                    }
                } else {
                    out.push(Line::from(vec![
                        Span::styled("  ✻ ", Style::new().fg(theme::FAINT)),
                        Span::styled(format!("thought for {:.1}s", self.ms as f32 / 1000.0), theme::faint()),
                    ]));
                }
            }
            Kind::Tool => {
                out.extend(self.render_tool(ctx));
                out.extend(self.picture_lines(ctx));
            }
            Kind::Help => out.extend(help::lines(width, &self.text)),
            Kind::Boxes(max) => out.extend(boxed::lines(width, *max, &self.boxes, &self.text)),
            Kind::Notice(color) => {
                let st = Style::new().fg(*color);
                // One wrapped paragraph per line, so multi-line notices (/status, /help) keep their breaks.
                for line in self.text.split('\n') {
                    out.extend(crate::text::wrap(
                        vec![Span::styled(line.to_string(), st)],
                        width,
                        vec![Span::raw("  ")],
                        vec![Span::raw("    ")],
                    ));
                }
            }
        }
        out
    }

    pub(super) fn needs_gap_after(&self, prev: &Block) -> bool {
        matches!(self.kind, Kind::User | Kind::Assistant)
            || (self.kind == Kind::Tool && !matches!(prev.kind, Kind::Tool))
    }

    fn is_settled_tool(&self) -> bool {
        self.kind == Kind::Tool && self.status != Status::Running
    }
}

impl Transcript {
    fn block_lines(
        &mut self,
        i: usize,
        width: u16,
        phase: f32,
        motion: &Motion,
        allow_gap: bool,
    ) -> Vec<Line<'static>> {
        let pinned = self.pinned.contains(&i);
        let b = &self.blocks[i];
        let expand = b.edit_open.unwrap_or(self.expand);

        let diff_k = motion.diff_progress(i);
        let collapse = if b.changes.is_some() && !expand && !pinned {
            motion.diff_rows(i, b.preview)
        } else {
            b.is_settled_tool().then(|| motion.collapse_rows(i, b.settled_tail_rows(expand || pinned))).flatten()
        };
        let dynamic = b.status == Status::Running || diff_k < 1.0 || collapse.is_some() || !allow_gap;
        if !dynamic
            && let Some((w, v, e, p, lines)) = self.cache.get(&i)
            && *w == width
            && *v == b.version
            && *e == expand
            && *p == pinned
        {
            return lines.clone();
        }
        let mut out = b.render_lines(RenderCtx {
            width: width as usize,
            phase,
            expand,
            pinned,
            motion_on: motion.on(),
            diff_k,
            collapse,
            cell: self.pictures.cell(),
            reasoning: self.reasoning,
        });
        // spacing: a blank line before user turns and assistant text
        if allow_gap && i > 0 && b.needs_gap_after(&self.blocks[i - 1]) {
            out.insert(0, Line::default());
        }
        if !dynamic {
            self.cache.insert(i, (width, b.version, expand, pinned, out.clone()));
        }
        out
    }

    /// Render the visible transcript window for `width` x `main_h` (or slice a
    /// pre-built splash body when the transcript is empty), updating scroll and
    /// returning `(visible_lines, first_line_index, motion_places)`.
    pub(crate) fn frame(
        &mut self,
        width: u16,
        main_h: u16,
        phase: f32,
        motion: &mut Motion,
        splash: Option<(Vec<Line<'static>>, Vec<Place>)>,
    ) -> (Vec<Line<'static>>, usize, Vec<Place>) {
        motion.settle_diffs();
        let (body, places) = match splash {
            Some(s) => s,
            None => {
                let mut lines = Vec::new();
                self.rows = vec![Place::default(); self.blocks.len()];
                let inner_w = width.saturating_sub(1);
                let units = group::partition_display(&self.blocks, self.expand, &self.pinned);
                for unit in units {
                    match unit {
                        group::DisplayUnit::Single(i) => {
                            let mut b = self.block_lines(i, inner_w, phase, motion, true);
                            motion.clip(i, &mut b); // an output still opening
                            let gap = usize::from(b.first().is_some_and(|l| l.spans.is_empty()));
                            let w = b.iter().map(Line::width).max().unwrap_or(0) as u16;
                            self.rows[i] = Place { left: 0, start: lines.len() + gap, len: b.len() - gap, width: w };
                            lines.extend(b);
                        }
                        group::DisplayUnit::Capsule { anchor, folded, running } => {
                            if anchor > 0 && !matches!(self.blocks[anchor - 1].kind, Kind::Tool) {
                                lines.push(Line::default());
                            }
                            let cap = group::render_capsule(&self.blocks, &folded, &running, inner_w as usize, phase);
                            let place = Place { left: 0, start: lines.len(), len: 1, width: cap.width() as u16 };
                            for idx in folded {
                                self.rows[idx] = place;
                            }
                            lines.push(cap);
                            for r in running {
                                let mut b = self.block_lines(r, inner_w, phase, motion, false);
                                motion.clip(r, &mut b);
                                let w = b.iter().map(Line::width).max().unwrap_or(0) as u16;
                                self.rows[r] = Place { left: 0, start: lines.len(), len: b.len(), width: w };
                                lines.extend(b);
                            }
                        }
                    }
                }
                (lines, self.rows.clone())
            }
        };
        let total = body.len();
        if self.scroll > 0 && total > self.last_total {
            self.scroll += total - self.last_total;
        }
        // A long patch can push its own header above the viewport. Keep
        // that header visible while the clicked block opens, then let go.
        if let Some(i) = self.reveal_edit
            && let Some(place) = self.rows.get(i)
        {
            let end = total.saturating_sub(self.scroll);
            if place.start < end.saturating_sub(main_h as usize) || place.start >= end {
                self.scroll = total.saturating_sub(place.start + main_h as usize);
            }
            if !motion.resizing(i) {
                self.reveal_edit = None;
            }
        }
        self.last_total = total;
        let max_scroll = total.saturating_sub(main_h as usize);
        self.scroll = self.scroll.min(max_scroll);
        let end = total - self.scroll;
        let start = end.saturating_sub(main_h as usize);
        self.last_view_end = end;
        (body[start..end].to_vec(), start, places)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(mode: ReasoningMode, expand: bool, pinned: bool) -> RenderCtx {
        RenderCtx {
            width: 80,
            phase: 0.0,
            expand,
            pinned,
            motion_on: false,
            diff_k: 1.0,
            collapse: None,
            cell: None,
            reasoning: mode,
        }
    }

    fn text_of(lines: &[Line]) -> String {
        lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn thought(status: Status, text: &str) -> Block {
        let mut b = Block::new(Kind::Reasoning, text);
        b.status = status;
        b.ms = 2100;
        b
    }

    #[test]
    fn summary_streams_the_indicator_alone_and_collapses_to_one_line() {
        let lines = thought(Status::Running, "let me look at the file first").render_lines(ctx(
            ReasoningMode::Summary,
            false,
            false,
        ));
        let text = text_of(&lines);
        assert_eq!(lines.len(), 1, "the indicator, no chatter: {text}");
        assert!(text.contains("✻ thinking"), "{text}");
        assert!(!text.contains("let me look"), "{text}");

        let lines = thought(Status::Ok, "let me look at the file first").render_lines(ctx(
            ReasoningMode::Summary,
            false,
            false,
        ));
        let text = text_of(&lines);
        assert_eq!(lines.len(), 1);
        assert!(text.contains("thought for 2.1s"), "{text}");
    }

    #[test]
    fn hidden_draws_nothing_unless_pinned_or_expanded() {
        for status in [Status::Running, Status::Ok] {
            let lines = thought(status, "let me look").render_lines(ctx(ReasoningMode::Hidden, false, false));
            assert!(lines.is_empty(), "hidden draws nothing: {}", text_of(&lines));
        }
        // Pinning or alt+o asks for this thought inline, so it wins.
        let pinned = thought(Status::Ok, "let me look").render_lines(ctx(ReasoningMode::Hidden, false, true));
        assert!(text_of(&pinned).contains("let me look"));
        let expanded = thought(Status::Ok, "let me look").render_lines(ctx(ReasoningMode::Hidden, true, false));
        assert!(text_of(&expanded).contains("let me look"));
    }

    #[test]
    fn preview_keeps_its_tail_and_expanded_shows_the_whole_thought() {
        let running = thought(Status::Running, "one\ntwo\nthree\nfour\nfive");
        let tail = text_of(&running.render_lines(ctx(ReasoningMode::Preview, false, false)));
        assert!(tail.contains("three") && tail.contains("four") && tail.contains("five"), "{tail}");
        assert!(!tail.contains("one"), "the tail is the last 3 lines: {tail}");

        let settled = thought(Status::Ok, "let me look at the file first");
        let text = text_of(&settled.render_lines(ctx(ReasoningMode::Expanded, false, false)));
        assert!(text.contains("let me look at the file first"), "{text}");
    }
}
