//! The input as drawn and its viewport: the text (or its placeholder)
//! wrapped under the `› ` prompt, where the cursor lands in it, and which
//! wrapped rows a bounded composer shows as it follows or scrolls (#551).
//! Columns are counted as drawn, so a pasted tab takes no column; a `(#N)`
//! paste chip is one unbreakable unit.

use super::Composer;
use crate::pastes;
use crate::theme;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

impl Composer {
    pub(super) fn follow_input(&mut self) {
        self.view_pinned = false;
    }

    /// The first wrapped row to draw for a viewport `height` rows tall holding
    /// `total` rows with the cursor on `cursor`. It follows the cursor until
    /// the wheel pins it elsewhere; then it keeps that row, clamped to the
    /// content (#551).
    pub(crate) fn view_top(&mut self, total: usize, cursor: usize, height: usize) -> usize {
        let height = height.max(1);
        self.view_total = total;
        self.view_height = height;
        let max_top = total.saturating_sub(height);
        self.view_top = self.view_top.min(max_top);
        if !self.view_pinned {
            if total <= height {
                self.view_top = 0;
            } else if cursor < self.view_top {
                self.view_top = cursor;
            } else if cursor >= self.view_top + height {
                self.view_top = cursor + 1 - height;
            }
            self.view_top = self.view_top.min(max_top);
        }
        self.view_top
    }

    /// Scroll the input viewport `delta` rows with the wheel; false when all
    /// rows already fit.
    pub(crate) fn scroll_view(&mut self, delta: i32) -> bool {
        if self.view_total <= self.view_height {
            return false;
        }
        let max_top = self.view_total - self.view_height;
        self.view_pinned = true;
        self.view_top = (self.view_top as i32 + delta).clamp(0, max_top as i32) as usize;
        true
    }

    pub(crate) fn lines(
        &self,
        width: usize,
        busy: bool,
        peer: Option<(&str, Option<&str>)>,
    ) -> (Vec<Line<'static>>, (u16, u16)) {
        let (sigil, sigil_color) = match peer {
            None => ("› ".to_string(), theme::ACCENT2),
            Some((id, None)) => (format!("⇄ {id} › "), theme::CYAN),
            Some((id, Some(lane))) => {
                let short = lane.split_once('-').map_or(lane, |(_, r)| r);
                (format!("⇄ {id}·{short} › "), theme::CYAN)
            }
        };
        let prompt_w = sigil.width();
        let avail = width.saturating_sub(prompt_w + 1).max(1);
        let line_w = width.saturating_sub(1);
        let mut lines: Vec<Line<'static>> = vec![];
        // Attachments waiting to ride the prompt: one indicator row each above
        // the input, so they are visible before they are sent. The cursor rows
        // below count past them.
        let attached = self.image_count();
        if attached > 0 {
            let text = format!("📎 {attached} image{} attached", if attached == 1 { "" } else { "s" });
            lines.push(Line::from(Span::styled(crate::text::fit(&text, line_w), Style::new().fg(theme::GREEN))));
        }
        for block in &self.blocks {
            let plain = format!("▌ {} pasted text · {}", pastes::label(block.id), block.summary());
            let line = if plain.width() <= line_w {
                Line::from(vec![
                    Span::styled("▌ ", Style::new().fg(theme::ACCENT2)),
                    Span::styled(pastes::label(block.id), pastes::chip_style()),
                    Span::styled(format!(" pasted text · {}", block.summary()), theme::dim()),
                ])
            } else {
                Line::from(Span::styled(crate::text::fit(&plain, line_w), theme::dim()))
            };
            lines.push(line);
        }
        let head = lines.len() as u16;
        let mut cur = (head, prompt_w as u16);
        let mut row = head as usize;
        let placeholder = self.input.is_empty();
        let text: String = if placeholder {
            match peer {
                None if busy => "queue a message… (esc to interrupt)".to_string(),
                None => "ask construct anything… (/help)".to_string(),
                Some((id, _)) if busy => format!("{id} is working… (esc to cancel)"),
                Some((id, _)) => format!("message {id}… (esc to return · ctrl+g switch)"),
            }
        } else {
            self.input.clone()
        };
        let hang = " ".repeat(prompt_w);
        let style = if placeholder { theme::faint() } else { Style::default() };
        let mut offset = 0usize;
        for para in text.split('\n') {
            let para_start = offset;
            offset += para.len() + 1;
            let prefix = if row == head as usize {
                Span::styled(sigil.clone(), Style::new().fg(sigil_color).add_modifier(Modifier::BOLD))
            } else {
                Span::raw(hang.clone())
            };
            let mut spans = vec![prefix];
            let mut chunk = String::new();
            let mut cw = 0usize;
            let mut prev: Option<char> = None;
            if !placeholder && self.cursor == para_start {
                cur = (row as u16, prompt_w as u16);
            }
            let mut bi = 0usize;
            while bi < para.len() {
                let abs = para_start + bi;
                if let Some(t) = pastes::at(&text, abs) {
                    let label = pastes::label(t.id);
                    let tw = label.width();
                    if cw > 0 && cw + tw > avail {
                        if !chunk.is_empty() {
                            spans.push(Span::styled(std::mem::take(&mut chunk), style));
                        }
                        lines.push(Line::from(std::mem::take(&mut spans)));
                        row += 1;
                        spans = vec![Span::raw(hang.clone())];
                        cw = 0;
                    }
                    if !chunk.is_empty() {
                        spans.push(Span::styled(std::mem::take(&mut chunk), style));
                    }
                    if !placeholder && self.cursor == abs {
                        cur = (row as u16, (prompt_w + cw) as u16);
                    }
                    spans.push(Span::styled(label, pastes::chip_style()));
                    cw += tw;
                    prev = None;
                    if !placeholder && self.cursor == t.end {
                        cur = (row as u16, (prompt_w + cw) as u16);
                    }
                    bi = t.end - para_start;
                    continue;
                }
                let c = para.get(bi..).and_then(|r| r.chars().next()).unwrap_or_default();
                let ch_len = c.len_utf8();
                let mut w = crate::text::cols_after(prev, c);
                if cw > 0 && cw + w > avail {
                    if !chunk.is_empty() {
                        spans.push(Span::styled(std::mem::take(&mut chunk), style));
                    }
                    lines.push(Line::from(std::mem::take(&mut spans)));
                    row += 1;
                    spans = vec![Span::raw(hang.clone())];
                    cw = 0;
                    w = crate::text::cols_after(None, c);
                }
                if !placeholder && self.cursor == abs {
                    cur = (row as u16, (prompt_w + cw) as u16);
                }
                chunk.push(c);
                cw += w;
                prev = Some(c);
                if !placeholder && self.cursor == abs + ch_len {
                    cur = (row as u16, (prompt_w + cw) as u16);
                }
                bi += ch_len;
            }
            if !chunk.is_empty() {
                spans.push(Span::styled(chunk, style));
            }
            lines.push(Line::from(spans));
            row += 1;
        }
        (lines, cur)
    }
}
