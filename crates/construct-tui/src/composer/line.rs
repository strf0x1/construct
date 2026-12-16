//! The input line as drawn: the text (or its placeholder) wrapped under the
//! `› ` prompt, and where the cursor lands in it. Columns are counted as
//! drawn, so a pasted tab takes no column.

use super::Composer;
use crate::theme;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

impl Composer {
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
        let avail = width.saturating_sub(prompt_w + 1).max(4);
        let mut lines: Vec<Line<'static>> = vec![];
        // A clipboard image waiting to ride the prompt (issue #490): one
        // indicator line above the input, so the user sees it is attached
        // before they type and send. The cursor rows below count past it.
        let attached = self.image_count();
        if attached > 0 {
            lines.push(Line::from(Span::styled(
                format!("📎 {attached} image{} attached", if attached == 1 { "" } else { "s" }),
                Style::new().fg(theme::GREEN),
            )));
        }
        let head = lines.len() as u16;
        let mut cur = (head, prompt_w as u16);
        let mut row = head;
        let mut offset = 0usize;
        let placeholder = self.input.is_empty();
        let text = if placeholder {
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
        for (pi, para) in text.split('\n').enumerate() {
            let mut chunk = String::new();
            let mut cw = 0;
            let mut chunks: Vec<(String, usize)> = vec![];
            let mut start = offset;
            for (bi, c) in para.char_indices() {
                let w = crate::text::cols_after(para.get(..bi).and_then(|p| p.chars().next_back()), c);
                if cw + w > avail {
                    chunks.push((std::mem::take(&mut chunk), start));
                    start = offset + bi;
                    cw = 0;
                }
                chunk.push(c);
                cw += w;
            }
            chunks.push((chunk, start));
            for (ci, (c, s)) in chunks.iter().enumerate() {
                let prefix = if pi == 0 && ci == 0 {
                    Span::styled(sigil.clone(), Style::new().fg(sigil_color).add_modifier(Modifier::BOLD))
                } else {
                    Span::raw(hang.clone())
                };
                let style = if placeholder { theme::faint() } else { Style::default() };
                lines.push(Line::from(vec![prefix, Span::styled(c.clone(), style)]));
                if !placeholder && self.cursor >= *s && self.cursor <= s + c.len() {
                    let before = self.input.get(*s..self.cursor).unwrap_or("");
                    cur = (row, (prompt_w + crate::text::cols(before)) as u16); // as drawn: a pasted tab is no column
                }
                row += 1;
            }
            offset += para.len() + 1;
        }
        (lines, cur)
    }
}
