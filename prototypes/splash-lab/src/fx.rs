//! Effects shared by every variant. The first three are construct's own
//! (motion/shaders.rs), copied verbatim in spirit; the tagline treatments
//! are new. Like construct's, they only recolor or swap glyphs of cells the
//! splash already drew, and never set a background.

use crate::pixels::Rng;
use crate::theme::{ACCENT, ACCENT2, CYAN, DIM, FAINT, WHITE, lerp, own};
use ratatui::style::Color;
use tachyonfx::{Effect, Interpolation, fx};

/// construct's luminous left-to-right beam reveal.
pub fn beam_reveal(ms: u32, edge: Color) -> Effect {
    fx::effect_fn_buf((), (ms, Interpolation::CubicOut), move |_, ctx, buf| {
        let a = ctx.area;
        let alpha = ctx.timer.alpha();
        let trail = 6.0f32;
        let head = alpha * (a.width as f32 + trail);
        for dy in 0..a.height {
            for dx in 0..a.width {
                let d = head - dx as f32;
                let cell = &mut buf[(a.x + dx, a.y + dy)];
                if alpha == 0.0 || d <= 0.0 {
                    cell.set_symbol(" ");
                } else if d < trail && alpha < 1.0 && !cell.symbol().trim().is_empty() {
                    if d < 1.3 {
                        cell.set_fg(WHITE);
                    } else {
                        let k = ((d - 1.3) / (trail - 1.3)).clamp(0.0, 1.0);
                        let mid = lerp(WHITE, edge, (k * 2.0).min(1.0));
                        cell.set_fg(lerp(mid, own(cell.fg), k));
                    }
                }
            }
        }
    })
}

/// construct's soft diagonal specular sheen.
pub fn sheen(ms: u32) -> Effect {
    fx::effect_fn_buf((), (ms, Interpolation::SineInOut), |_, ctx, buf| {
        let a = ctx.area;
        let band = 7.0f32;
        let span = a.width as f32 + a.height as f32 * 2.0 + band * 2.0;
        let pos = ctx.timer.alpha() * span - band;
        for dy in 0..a.height {
            for dx in 0..a.width {
                let cell = &mut buf[(a.x + dx, a.y + dy)];
                if cell.symbol().trim().is_empty() {
                    continue;
                }
                let dist = ((dx as f32 + dy as f32 * 2.0) - pos).abs();
                if dist < band {
                    let k = (1.0 - dist / band).powi(2) * 0.72;
                    cell.set_fg(lerp(own(cell.fg), WHITE, k));
                }
            }
        }
    })
}

/// construct's divider rule drawing itself out with a bright `━` tip.
pub fn rule_draw(ms: u32) -> Effect {
    fx::effect_fn_buf((), (ms, Interpolation::CubicOut), |_, ctx, buf| {
        let a = ctx.area;
        let alpha = ctx.timer.alpha();
        let trail = 5.0f32;
        let head = alpha * (a.width as f32 + trail);
        for dx in 0..a.width {
            let d = head - dx as f32;
            let cell = &mut buf[(a.x + dx, a.y)];
            if alpha == 0.0 || d <= 0.0 {
                cell.set_symbol(" ");
            } else if d < 1.2 && alpha < 1.0 {
                cell.set_symbol("━").set_fg(WHITE);
            } else if d < trail && alpha < 1.0 {
                let k = ((d - 1.2) / (trail - 1.2)).clamp(0.0, 1.0);
                cell.set_fg(lerp(ACCENT, FAINT, k));
            }
        }
    })
}

/// The rule grows out from its middle both ways, each arm with a bright tip.
pub fn rule_split(ms: u32) -> Effect {
    fx::effect_fn_buf((), (ms, Interpolation::CubicOut), |_, ctx, buf| {
        let a = ctx.area;
        let alpha = ctx.timer.alpha();
        let mid = a.width as f32 / 2.0;
        let reach = alpha * (mid + 4.0);
        for dx in 0..a.width {
            let d = reach - (dx as f32 + 0.5 - mid).abs();
            let cell = &mut buf[(a.x + dx, a.y)];
            if alpha == 0.0 || d <= 0.0 {
                cell.set_symbol(" ");
            } else if d < 1.2 && alpha < 1.0 {
                cell.set_symbol("━").set_fg(WHITE);
            } else if d < 5.0 && alpha < 1.0 {
                cell.set_fg(lerp(ACCENT2, FAINT, (d - 1.2) / 3.8));
            }
        }
    })
}

/// A cascade part: wait `delay`, then beam in over `ms`.
pub fn cascade(delay: u32, ms: u32, edge: Color) -> Effect {
    fx::prolong_start(delay, beam_reveal(ms, edge))
}

/// The `◆ ` that opens a tagline: its treatments start after it.
const MARK: u16 = 2;

/// The tagline types itself out behind a lavender caret, which blinks twice
/// at the end of the line and goes.
pub fn typewriter(ms: u32) -> Effect {
    fx::effect_fn_buf((), (ms, Interpolation::Linear), |_, ctx, buf| {
        let a = ctx.area;
        let t = ctx.timer.alpha();
        let n = (0..a.width).rposition(|dx| !buf[(a.x + dx, a.y)].symbol().trim().is_empty()).map_or(0, |p| p + 1);
        let typed = MARK + ((t / 0.72).min(1.0) * n.saturating_sub(MARK as usize) as f32) as u16;
        for dx in typed as usize..a.width as usize {
            buf[(a.x + dx as u16, a.y)].set_symbol(" ");
        }
        let blink = t < 0.72 || ((t - 0.72) / 0.07) as u32 % 2 == 0;
        let caret = (typed as usize + 1).min(a.width as usize - 1) as u16;
        if t < 1.0 && blink && typed < a.width {
            let at = if (typed as usize) < n { typed } else { caret };
            buf[(a.x + at, a.y)].set_symbol("▍").set_fg(ACCENT2);
        }
    })
}

/// The tagline decodes: each letter flickers through noise and locks in,
/// left to right, the newest lock briefly bright.
pub fn decode(ms: u32, seed: u64) -> Effect {
    const NOISE: &[char] = &['a', 'e', 'k', 'r', 's', 'x', '0', '1', '7', '/', ':', '·', '<', '>', '+', '=', '*'];
    fx::effect_fn_buf(Rng::new(seed), (ms, Interpolation::Linear), |rng, ctx, buf| {
        let a = ctx.area;
        let t = ctx.timer.alpha();
        let w = a.width.max(1) as f32;
        for dx in MARK..a.width {
            let cell = &mut buf[(a.x + dx, a.y)];
            if cell.symbol().trim().is_empty() {
                continue;
            }
            let x = dx as f32 / w;
            let (start, lock) = (x * 0.35, 0.3 + x * 0.6);
            if t < start || t == 0.0 {
                cell.set_symbol(" ");
            } else if t < lock {
                let c = NOISE[(rng.next() * NOISE.len() as f32) as usize % NOISE.len()];
                cell.set_symbol(&c.to_string()).set_fg(lerp(FAINT, DIM, rng.next()));
            } else if t < lock + 0.08 && t < 1.0 {
                let k = (t - lock) / 0.08;
                cell.set_fg(lerp(CYAN, own(cell.fg), k));
            }
        }
    })
}

/// A short glint on the ◆ that opens the tagline: it flares and settles.
pub fn glint(ms: u32) -> Effect {
    fx::effect_fn_buf((), (ms, Interpolation::Linear), |_, ctx, buf| {
        let a = ctx.area;
        let t = ctx.timer.alpha();
        if t >= 1.0 {
            return;
        }
        let k = (t * std::f32::consts::PI).sin();
        let cell = &mut buf[(a.x, a.y)];
        if cell.symbol() == "◆" {
            cell.set_fg(lerp(ACCENT2, WHITE, k));
        }
    })
}
