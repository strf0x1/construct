//! Cube: a lockup, an emblem beside the keystone wordmark. The emblem is a
//! real cube rendered into braille (`render`); at rest it sits isometric,
//! so its top face is the ◆ construct wears in the status bar. The intro
//! turns it in as a wireframe, sets it down, fills it solid from the
//! bottom, then beams the wordmark in beside it.

mod render;

use super::follow::{Tagline, after};
use super::pixels::braille;
use super::{Art, Logo, Stage, font};
use crate::motion::splash::{EMBLEM, TITLE, WORD};
use crate::motion::{beam_reveal, sheen};
use crate::theme::{ACCENT, ACCENT2, FAINT, lerp};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use render::{ISO_PITCH, ISO_YAW, Pose};
use tachyonfx::{Effect, Interpolation, fx};

pub(super) const LOGO: Logo = Logo { name: "cube", art, intro, exit: None };

/// The emblem's size in cells, and the gap before the wordmark.
const EW: u16 = 9;
const EH: u16 = 5;
const GAP: u16 = 3;

fn art(width: u16) -> Option<Art> {
    let word = font::wordmark_half();
    let ww = word.first().map_or(0, |r| r.chars().count()) as u16;
    let full = EW + GAP + ww;
    if width < full + 4 {
        return None;
    }
    let cube = render::render(Pose::REST, EW, EH);
    let rows =
        cube.iter()
            .enumerate()
            .map(|(r, cells)| {
                let mut spans: Vec<Span<'static>> = cells
                    .iter()
                    .map(|(bits, c)| Span::styled(braille(*bits), Style::new().fg(c.unwrap_or(FAINT))))
                    .collect();
                spans.push(Span::raw(" ".repeat(GAP as usize)));
                if let Some(row) = r.checked_sub(1).and_then(|i| word.get(i)) {
                    let n = ww.max(1) as f32;
                    spans.extend(row.chars().enumerate().map(|(i, ch)| {
                        Span::styled(ch.to_string(), Style::new().fg(lerp(ACCENT, ACCENT2, i as f32 / n)))
                    }));
                }
                Line::from(spans)
            })
            .collect();
    Some(Art {
        rows,
        width: full,
        subs: vec![(EMBLEM, Rect::new(0, 0, EW, EH)), (WORD, Rect::new(EW + GAP, 1, ww, 3))],
    })
}

fn intro(stage: &Stage) -> Vec<(usize, Effect)> {
    let mut v = vec![
        (EMBLEM, spin(1700)),
        (WORD, fx::prolong_start(1250, beam_reveal(760, ACCENT2))),
        (TITLE, fx::prolong_start(2070, sheen(700))),
    ];
    v.extend(after(1510, Tagline::Type, false, stage.seed));
    v
}

/// The cube turns in from edge-on as a wireframe and settles (a soft
/// overshoot) into its resting pose, then fills solid from the bottom and
/// its edges fade into seams.
fn spin(ms: u32) -> Effect {
    fx::effect_fn_buf((), (ms, Interpolation::Linear), |_, ctx, buf| {
        let (a, t) = (ctx.area, ctx.timer.alpha());
        if t >= 1.0 {
            return;
        }
        let turn = (t / 0.72).min(1.0);
        let (k, u) = (1.4f32, turn - 1.0);
        let back_out = 1.0 + (k + 1.0) * u * u * u + k * u * u;
        let settle = 1.0 - (1.0 - turn).powi(3);
        let pose = Pose {
            yaw: ISO_YAW - (1.0 - back_out) * std::f32::consts::PI * 1.5,
            pitch: ISO_PITCH * settle,
            scale: 0.62 + 0.38 * settle,
            fill: ((t - 0.72) / 0.22).clamp(0.0, 1.0),
            wire: 1.0 - ((t - 0.85) / 0.15).clamp(0.0, 1.0),
        };
        for (y, row) in render::render(pose, EW.min(a.width), a.height).iter().enumerate() {
            for (x, (bits, c)) in row.iter().enumerate() {
                let cell = &mut buf[(a.x + x as u16, a.y + y as u16)];
                cell.set_symbol(&braille(*bits));
                if let Some(c) = c {
                    cell.set_fg(*c);
                }
            }
        }
    })
}
