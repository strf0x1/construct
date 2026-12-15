//! What follows a logo in: the tagline's entrance (a beam, a typewriter, or
//! a decode), a glint on its ◆, the divider rule, and the session rows and
//! hints cascading after. Each logo picks a tagline entrance and a delay;
//! like all of construct's motion, these only swap glyphs and recolor cells
//! the splash drew, and never set a background.

use super::pixels::Rng;
use crate::motion::splash::{HINTS, MARK, ROWS, RULE, TAGLINE};
use crate::motion::{WHITE, beam_reveal, own, rule_draw};
use crate::theme::{ACCENT, ACCENT2, CYAN, DIM, FAINT, lerp};
use tachyonfx::{Effect, Interpolation, fx};

/// How the tagline arrives.
#[derive(Clone, Copy)]
pub(super) enum Tagline {
    /// construct's beam, like the rest of the splash.
    Beam,
    /// Typed out behind a lavender caret that waits beside the ◆.
    Type,
    /// Letters flicker through noise and lock in, left to right.
    Decode,
}

/// The `◆ ` that opens the tagline; entrances start after it.
const MARK_W: u16 = 2;

/// The tagline (from `delay`), then the rule, rows and hints after it. A
/// `split` rule grows from its middle; otherwise it draws left to right.
pub(super) fn after(delay: u32, tagline: Tagline, split: bool, seed: u64) -> Vec<(usize, Effect)> {
    let body = match tagline {
        Tagline::Beam => beam_reveal(550, ACCENT2),
        Tagline::Type => typewriter(1300),
        Tagline::Decode => decode(900, seed),
    };
    vec![
        (TAGLINE, fx::prolong_start(delay, body)),
        (MARK, fx::prolong_start(delay + 60, glint(420))),
        (RULE, fx::prolong_start(delay + 120, if split { rule_split(560) } else { rule_draw(520) })),
        (ROWS, fx::prolong_start(delay + 260, beam_reveal(550, ACCENT))),
        (HINTS, fx::prolong_start(delay + 420, beam_reveal(520, ACCENT))),
    ]
}

/// The rule grows out from its middle both ways, each arm a bright tip.
fn rule_split(ms: u32) -> Effect {
    fx::effect_fn_buf((), (ms, Interpolation::CubicOut), |_, ctx, buf| {
        let a = ctx.area;
        let alpha = ctx.timer.alpha();
        let mid = a.width.saturating_sub(2) as f32 / 2.0; // the rect carries two columns of slack
        let reach = alpha * (mid + 4.0);
        for dx in 0..a.width {
            let d = reach - (dx as f32 + 0.5 - mid).abs();
            let cell = &mut buf[(a.x + dx, a.y)];
            if alpha == 0.0 || d <= 0.0 {
                cell.set_symbol(" ");
            } else if d < 1.2 && alpha < 1.0 && !cell.symbol().trim().is_empty() {
                cell.set_symbol("━").set_fg(WHITE);
            } else if d < 5.0 && alpha < 1.0 {
                cell.set_fg(lerp(ACCENT2, FAINT, (d - 1.2) / 3.8));
            }
        }
    })
}

/// Typed out behind a caret, which blinks twice at the end of the line and
/// goes. Before it starts, the caret waits beside the ◆.
fn typewriter(ms: u32) -> Effect {
    fx::effect_fn_buf((), (ms, Interpolation::Linear), |_, ctx, buf| {
        let a = ctx.area;
        let t = ctx.timer.alpha();
        let n = (0..a.width).rposition(|dx| !buf[(a.x + dx, a.y)].symbol().trim().is_empty()).map_or(0, |p| p + 1);
        let typed = MARK_W + ((t / 0.72).min(1.0) * n.saturating_sub(MARK_W as usize) as f32) as u16;
        for dx in typed..a.width {
            buf[(a.x + dx, a.y)].set_symbol(" ");
        }
        let blink = t < 0.72 || (((t - 0.72) / 0.07) as u32).is_multiple_of(2);
        let at = if (typed as usize) < n { typed } else { typed + 1 };
        if t < 1.0 && blink && at < a.width {
            buf[(a.x + at, a.y)].set_symbol("▍").set_fg(ACCENT2);
        }
    })
}

/// Each letter flickers through noise and locks in, left to right, the
/// newest lock briefly cyan.
fn decode(ms: u32, seed: u64) -> Effect {
    const NOISE: [char; 17] = ['a', 'e', 'k', 'r', 's', 'x', '0', '1', '7', '/', ':', '·', '<', '>', '+', '=', '*'];
    fx::effect_fn_buf(Rng::new(seed), (ms, Interpolation::Linear), |rng, ctx, buf| {
        let a = ctx.area;
        let t = ctx.timer.alpha();
        let w = a.width.max(1) as f32;
        for dx in MARK_W..a.width {
            let cell = &mut buf[(a.x + dx, a.y)];
            if cell.symbol().trim().is_empty() {
                continue;
            }
            let x = dx as f32 / w;
            let (start, lock) = (x * 0.35, 0.3 + x * 0.6);
            if t == 0.0 || t < start {
                cell.set_symbol(" ");
            } else if t < lock {
                let c = NOISE[(rng.next() * NOISE.len() as f32) as usize % NOISE.len()];
                cell.set_symbol(&c.to_string()).set_fg(lerp(FAINT, DIM, rng.next()));
            } else if t < lock + 0.08 && t < 1.0 {
                cell.set_fg(lerp(CYAN, own(cell.fg), (t - lock) / 0.08));
            }
        }
    })
}

/// The ◆ flares white and settles back.
fn glint(ms: u32) -> Effect {
    fx::effect_fn_buf((), (ms, Interpolation::Linear), |_, ctx, buf| {
        let (a, t) = (ctx.area, ctx.timer.alpha());
        let cell = &mut buf[(a.x, a.y)];
        if t < 1.0 && cell.symbol() == "◆" {
            cell.set_fg(lerp(ACCENT2, WHITE, (t * std::f32::consts::PI).sin()));
        }
    })
}
