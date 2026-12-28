//! Request clicks and wheel events only while an edit control is on screen.
//! Track the last painted rectangles so padding, scrolling and motion agree.

use super::App;
use crate::transcript::Scroll;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};
use ratatui::text::Line;
use std::io::{Result, Write};

// Normal tracking + SGR coordinates. Avoid all-motion tracking and idle redraws.
const ON: &[u8] = b"\x1b[?1000h\x1b[?1006h";
pub(crate) const OFF: &[u8] = b"\x1b[?1006l\x1b[?1000l";

#[derive(Default)]
pub(super) struct Mouse {
    targets: Vec<(Rect, Option<usize>)>,
    /// The composer viewport while it holds rows the wheel can scroll.
    composer: Option<Rect>,
}

impl App {
    pub(super) fn edit_targets(
        &mut self,
        out: &mut impl Write,
        visible: &[Line<'_>],
        start: usize,
        main_h: u16,
        activity: &Line<'_>,
        composer: Option<Rect>,
    ) -> Result<()> {
        let mouse = &mut self.mouse;
        let was_on = !mouse.targets.is_empty() || mouse.composer.is_some();
        mouse.targets.clear();
        mouse.composer = None;
        if self.browser.is_none()
            && self.picker.is_none()
            && self.files.is_none()
            && self.prompt_view.is_none()
            && self.diff_view.is_none()
            && self.inspector.is_none()
            && self.prompts.is_empty()
            && !self.peers.covers_transcript()
            && !self.turn.switching()
            && std::env::var("CONSTRUCT_EDIT_MOUSE").as_deref() != Ok("off")
        {
            let pad = main_h.saturating_sub(visible.len() as u16);
            for (i, row) in self.transcript.edit_headers() {
                if let Some(offset) = row.checked_sub(start)
                    && let Some(line) = visible.get(offset)
                {
                    mouse
                        .targets
                        .push((Rect::new(2, pad + offset as u16, (line.width() as u16).saturating_sub(2), 1), Some(i)));
                }
            }
            if !self.turn.busy() && activity.width() > 2 {
                mouse.targets.push((Rect::new(2, main_h, activity.width() as u16 - 2, 1), None));
            }
            mouse.composer = composer;
        }
        let on = !mouse.targets.is_empty() || mouse.composer.is_some();
        if was_on != on {
            out.write_all(if on { ON } else { OFF })?;
        }
        Ok(())
    }

    pub(crate) fn handle_mouse(&mut self, event: MouseEvent) -> bool {
        if let Some(view) = self.diff_view.as_mut() {
            match event.kind {
                MouseEventKind::ScrollUp => view.scroll_by(-3),
                MouseEventKind::ScrollDown => view.scroll_by(3),
                _ => return false,
            }
            return true;
        }
        if self.mouse.targets.is_empty() && self.mouse.composer.is_none() {
            return false;
        }
        let pos = Position::new(event.column, event.row);
        match event.kind {
            MouseEventKind::ScrollUp => {
                if self.mouse.composer.is_some_and(|rect| rect.contains(pos)) {
                    self.composer.scroll_view(-3);
                } else {
                    self.transcript.scroll_by(Scroll::Up(3));
                }
            }
            MouseEventKind::ScrollDown => {
                if self.mouse.composer.is_some_and(|rect| rect.contains(pos)) {
                    self.composer.scroll_view(3);
                } else {
                    self.transcript.scroll_by(Scroll::Down(3));
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let Some((_, index)) = self.mouse.targets.iter().find(|(rect, _)| rect.contains(pos)) else {
                    return false;
                };
                self.transcript.toggle_edits(*index, &mut self.motion);
            }
            _ => return false,
        }
        true
    }
}
