//! Motion for Wave Capsules and the Tool Inspector overlay:
//! - Completing a call inside a capsule pulses the capsule row left-to-right.
//! - Pinning/unpinning a single call eases only that block's height (`grow.rs`)
//!   and washes its header in lavender.
//! - Opening the Tool Inspector draws its rounded border from the bottom center
//!   (`shaders::border_draw`), moving selection sweeps the highlighted row, and
//!   closing dissolves the last frame as a ghost over the transcript.

use super::shaders::{border_draw, ghost};
use super::{FLASH_ERR, FLASH_OK, Motion, Target, WHITE};
use crate::theme;
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::Rect;
use ratatui::style::Color;
use tachyonfx::pattern::SweepPattern;
use tachyonfx::{Duration, Effect, EffectRenderer, Interpolation, fx};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Part {
    Edge,
    Inner,
    Selected,
}

#[derive(Default)]
pub(super) struct InspectorMotion {
    last: Option<(Rect, Vec<Cell>, Option<u16>)>,
    fx: Vec<(Part, Effect)>,
    ghost: Option<(Rect, Effect)>,
}

impl InspectorMotion {
    pub(super) fn running(&self) -> bool {
        !self.fx.is_empty() || self.ghost.is_some()
    }
}

impl Motion {
    /// A tool call settled inside the capsule anchored at `anchor`: flash its
    /// header and sweep the capsule row left-to-right.
    pub(crate) fn capsule_pulse(&mut self, anchor: usize, ok: bool) {
        if !self.on {
            return;
        }
        self.wake();
        let flash = if ok { FLASH_OK } else { FLASH_ERR };
        let sweep = fx::fade_from_fg(flash, (480, Interpolation::QuadOut)).with_pattern(SweepPattern::left_to_right(8));
        self.fx.retain(|(t, _)| *t != Target::Head(anchor));
        self.fx.push((Target::Head(anchor), sweep));
    }

    /// The user pinned or unpinned a single block from the Tool Inspector: ease
    /// just that block's body height and tint its header.
    pub(crate) fn toggle_pin(&mut self, block: usize, prev_body_rows: usize, pinned: bool) {
        if !self.on {
            return;
        }
        self.wake();
        self.toggle_expand(vec![(block, prev_body_rows)]);
        let tint = if pinned { theme::ACCENT2 } else { theme::DIM };
        let sweep = fx::fade_from_fg(tint, (420, Interpolation::QuadOut)).with_pattern(SweepPattern::left_to_right(8));
        self.fx.push((Target::Head(block), sweep));
    }

    /// The Tool Inspector was just drawn over `area`. On its first frame, draw
    /// its rounded border from bottom-center; on selection movement, sweep the
    /// highlighted row once; snapshot raw cells each frame for the close ghost.
    pub(crate) fn inspector_open(&mut self, buf: &mut Buffer, area: Rect) {
        if !self.on {
            return;
        }
        let area = area.intersection(buf.area);
        if area.width < 4 || area.height < 4 {
            return;
        }
        let inner = Rect {
            x: area.x + 1,
            y: area.y + 1,
            width: area.width.saturating_sub(2),
            height: area.height.saturating_sub(2),
        };
        let sel = (inner.y..inner.bottom())
            .find(|y| (inner.x..inner.right()).any(|x| buf.cell((x, *y)).is_some_and(|c| c.bg == theme::SELECTED_BG)));

        match self.inspector.last.as_ref() {
            Some((_, _, prev_sel)) => {
                if *prev_sel != sel && sel.is_some() {
                    self.wake();
                    let sweep = fx::fade_from_fg(WHITE, (260, Interpolation::QuadOut))
                        .with_pattern(SweepPattern::left_to_right(6));
                    self.inspector.fx.retain(|(p, _)| *p != Part::Selected);
                    self.inspector.fx.push((Part::Selected, sweep));
                }
            }
            None => {
                self.wake();
                self.inspector.ghost = None;
                self.inspector.fx = vec![
                    (
                        Part::Inner,
                        fx::fade_from_fg(theme::FAINT, (260, Interpolation::QuadOut))
                            .with_pattern(SweepPattern::left_to_right(10)),
                    ),
                    (Part::Edge, border_draw(340, theme::ACCENT)),
                ];
            }
        }
        let cells = area.positions().map(|p| buf[p].clone()).collect();
        self.inspector.last = Some((area, cells, sel));
        let dt = self.frame;
        for (part, e) in &mut self.inspector.fx {
            let r = match part {
                Part::Edge => area,
                Part::Inner => inner,
                Part::Selected => match sel {
                    Some(y) => Rect { y, height: 1, ..inner },
                    None => continue,
                },
            };
            buf.render_effect(e, r, dt);
        }
        self.inspector.fx.retain(|(_, e)| e.running());
    }

    /// The Tool Inspector closed: arm a short scatter-dissolve ghost tinted
    /// lavender when pinning, dim when dismissing.
    pub(crate) fn inspector_closed(&mut self, pinned: bool) {
        self.inspector.fx.clear();
        let Some((area, cells, sel)) = self.inspector.last.take() else {
            return;
        };
        if !self.on {
            return;
        }
        self.wake();
        let tint: Color = if pinned { theme::ACCENT2 } else { theme::DIM };
        let sel_rel = sel.and_then(|y| y.checked_sub(area.y)).map(|dy| dy..dy + 1);
        self.inspector.ghost = Some((area, ghost(cells, sel_rel, tint, 260)));
    }

    /// Render a dissolving Tool Inspector ghost (if any) over the finished frame.
    pub(crate) fn inspector_ghost(&mut self, buf: &mut Buffer) {
        let Some((area, mut e)) = self.inspector.ghost.take() else {
            return;
        };
        let dt: Duration = self.frame;
        let r = area.intersection(buf.area);
        if !r.is_empty() {
            buf.render_effect(&mut e, r, dt);
        }
        if e.running() {
            self.inspector.ghost = Some((area, e));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::widgets::{Block, BorderType, Widget};

    fn modal_frame(b: &mut Buffer, area: Rect, sel: u16) {
        Block::bordered().border_type(BorderType::Rounded).render(area, b);
        for x in area.x + 2..area.x + area.width - 2 {
            b[(x, area.y + 1 + sel)].set_bg(theme::SELECTED_BG);
        }
    }

    #[test]
    fn inspector_draws_border_sweeps_selection_and_dissolves_on_close() {
        let mut m = Motion::new(true);
        let area = Rect::new(2, 1, 36, 8);
        let mut b = Buffer::empty(Rect::new(0, 0, 40, 12));
        modal_frame(&mut b, area, 0);
        m.frame = Duration::from_millis(20);
        m.inspector_open(&mut b, area);
        assert!(m.running());
        assert_eq!(b[(area.x + area.width / 2, area.y)].symbol(), " ", "top border not reached yet");
        for _ in 0..8 {
            let mut f = Buffer::empty(Rect::new(0, 0, 40, 12));
            modal_frame(&mut f, area, 0);
            m.frame = Duration::from_millis(80);
            m.inspector_open(&mut f, area);
        }
        // Moving selection triggers Selected sweep.
        let mut f = Buffer::empty(Rect::new(0, 0, 40, 12));
        modal_frame(&mut f, area, 1);
        m.frame = Duration::from_millis(16);
        m.inspector_open(&mut f, area);
        assert!(m.inspector.fx.iter().any(|(p, _)| *p == Part::Selected));

        // Closing arms the ghost, which runs out cleanly.
        m.inspector_closed(true);
        assert!(m.inspector.ghost.is_some());
        for _ in 0..8 {
            let mut bg = Buffer::empty(Rect::new(0, 0, 40, 12));
            m.frame = Duration::from_millis(80);
            m.inspector_ghost(&mut bg);
        }
        assert!(m.inspector.ghost.is_none());
    }
}
