//! Moves that pick a whole logo up. `drop`: it falls in from above, lands
//! with a bounce and a white flash along its base, and kicks dust out
//! sideways. `slice`: a blade streaks up through the logo on a `╱`, the cut
//! glows, the halves slide apart and flicker out like a dying tube, and the
//! logo stays gone. Both move whole cells, so they work on any logo, and
//! never paint over a cell something else drew.

use super::pixels::{Rng, braille, braille_bit, braille_decode};
use super::{Cut, Inset};
use crate::motion::{WHITE, own};
use crate::theme::{CYAN, DIM, FAINT, lerp};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::Rect;
use ratatui::style::Color;
use tachyonfx::{Effect, Interpolation, fx};

/// Put a logo cell down at (x, y) in `a`, recolored, if it has a glyph and
/// lands on a blank cell.
fn put(buf: &mut Buffer, a: Rect, (x, y): (i32, i32), c: &Cell, fg: Color) {
    let inside = x >= a.x as i32 && y >= a.y as i32 && x < a.right() as i32 && y < a.bottom() as i32;
    if !inside || c.symbol().trim().is_empty() {
        return;
    }
    if let Some(dst) = buf.cell_mut((x as u16, y as u16)).filter(|d| d.symbol().trim().is_empty()) {
        *dst = c.clone();
        dst.set_fg(fg);
    }
}

/// The logo falls from above its place in the area, lands, bounces once and
/// kicks up dust along the row under it.
pub(super) fn drop(ms: u32, title: Inset, seed: u64) -> Effect {
    const FALL: f32 = 0.42;
    fx::effect_fn_buf(Rng::new(seed), (ms, Interpolation::Linear), move |rng, ctx, buf| {
        let (a, t) = (ctx.area, ctx.timer.alpha());
        let logo = title.rect(a);
        if t >= 1.0 || logo.is_empty() {
            return;
        }
        let mut cells = Vec::with_capacity(logo.area() as usize);
        for p in logo.positions() {
            cells.push(buf[p].clone());
            buf[p].set_symbol(" ");
        }
        let w = logo.width as i32;
        let (dy, falling) = if t < FALL {
            let u = t / FALL;
            (-((logo.bottom() - a.y) as f32) * (1.0 - u * u), u)
        } else {
            (-(std::f32::consts::PI * ((t - FALL) / 0.16).min(1.0)).sin(), 0.0)
        };
        let dy = dy.round() as i32;
        let at = |i: usize, lift: i32| (logo.x as i32 + i as i32 % w, logo.y as i32 + i as i32 / w + dy - lift);
        if falling > 0.3 {
            // a trail above it: the top row smeared upward, fading
            for back in 1..=2 {
                for (i, c) in cells.iter().take(w as usize).enumerate() {
                    put(buf, a, at(i, back), c, lerp(own(c.fg), FAINT, 0.55 + 0.2 * back as f32));
                }
            }
        }
        let flash = if t >= FALL { (1.0 - (t - FALL) / 0.14).clamp(0.0, 1.0) } else { 0.0 };
        for (i, c) in cells.iter().enumerate() {
            let base = i as i32 / w + 1 == logo.height as i32;
            put(buf, a, at(i, 0), c, lerp(own(c.fg), WHITE, if base { flash } else { flash * 0.45 }));
        }
        if t >= FALL && logo.bottom() < a.bottom() {
            dust(buf, a, logo, (t - FALL) / 0.4, rng.clone());
        }
    })
}

/// Dots blown out both ways along the row under `logo`, thinning as `d`
/// runs 0 → 1. The same `rng` each frame: the same puff, moving.
fn dust(buf: &mut Buffer, a: Rect, logo: Rect, d: f32, mut rng: Rng) {
    let d = d.min(1.0);
    let row = logo.bottom();
    let mut bits = vec![0u8; a.width as usize];
    for _ in 0..34 {
        let (from, speed, up, gone) = (rng.next(), 0.4 + rng.next() * 0.9, rng.next(), rng.next());
        let dir = if from < 0.5 { -1.0 } else { 1.0 };
        let x0 = (logo.x - a.x) as f32 * 2.0 + from * logo.width as f32 * 2.0;
        let x = x0 + dir * speed * 26.0 * (1.0 - (1.0 - d).powi(2));
        if gone < d * 1.1 || x < 0.0 || x >= a.width as f32 * 2.0 {
            continue;
        }
        let y = (up * 2.0 + d * 3.0).min(3.0);
        if let Some(b) = bits.get_mut((x / 2.0) as usize) {
            *b |= braille_bit(x as usize % 2, y as usize);
        }
    }
    for (cx, b) in bits.iter().enumerate().filter(|(_, b)| **b != 0) {
        if let Some(cell) = buf.cell_mut((a.x + cx as u16, row)).filter(|c| braille_decode(c.symbol()).is_some()) {
            cell.set_symbol(&braille(*b)).set_fg(lerp(DIM, FAINT, d));
        }
    }
}

/// A fixed pseudo-random threshold in [0, 1) per cell (as `motion`'s ghost).
fn scatter(x: u16, y: u16) -> f32 {
    let (x, y) = (u32::from(x) + 1, u32::from(y) + 1);
    let h = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(2_246_822_519)).wrapping_mul(3_266_489_917);
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// The blade: a `╱` streaks up through the logo and the cut glows, then the
/// halves slide apart along it and flicker out like a dying tube. On its
/// first frame it copies the title and marks it `cut`, so the splash stops
/// drawing it; from then on it plays that copy over blank cells, and when it
/// runs out the logo is gone. Played over the title's halo.
pub(super) fn slice(ms: u32, title: Inset, seed: u64, cut: Cut) -> Effect {
    const CUT: f32 = 0.16; // the blade's streak
    const HOLD: f32 = 0.24; // the cut glows before the halves part
    let state = (None::<(usize, Vec<Cell>)>, Rng::new(seed), cut);
    fx::effect_fn_buf(state, (ms, Interpolation::Linear), move |(copy, rng, cut), ctx, buf| {
        let (a, t) = (ctx.area, ctx.timer.alpha());
        let logo = title.rect(a);
        if logo.is_empty() {
            return;
        }
        let (w, cells) = copy.get_or_insert_with(|| {
            cut.set();
            (logo.width.max(1) as usize, logo.positions().map(|p| buf[p].clone()).collect())
        });
        // the splash drew it this frame if it had not yet seen the cut
        for p in logo.positions() {
            buf[p].set_symbol(" ");
        }
        if t >= 1.0 {
            return;
        }
        // the cut runs bottom left to top right, one cell across per row up
        let mid = (logo.x as f32 + logo.width as f32 / 2.0, logo.y as f32 + logo.height as f32 / 2.0);
        let cut_x = |y: f32| mid.0 + (mid.1 - y - 0.5);
        let reach = (t / CUT).min(1.0);
        let u = ((t - HOLD) / (1.0 - HOLD)).max(0.0);
        let e = 1.0 - (1.0 - u).powi(3);
        // mostly sideways, a row of drift: the halves part, they don't fall
        let (sx, sy) = ((e * 12.0).round() as i32, (e * 1.2).round() as i32);
        let mut frame = rng.clone();
        rng.next(); // the flicker changes every frame
        let lit = [frame.next() > u * u * 0.9, frame.next() > u * u * 0.9];
        for (i, c) in cells.iter().enumerate() {
            let (x, y) = ((i % *w) as u16, (i / *w) as u16);
            let (ax, ay) = (logo.x + x, logo.y + y);
            let near = (ax as f32 + 0.5 - cut_x(ay as f32)).abs();
            if t < HOLD {
                let reached = ay as f32 >= a.bottom() as f32 - reach * a.height as f32;
                let k = if near < 1.6 && reached { 1.0 - near / 1.6 } else { 0.0 };
                put(buf, a, (ax as i32, ay as i32), c, lerp(own(c.fg), WHITE, k));
                continue;
            }
            let left = (ax as f32 + 0.5) < cut_x(ay as f32);
            if !lit[usize::from(left)] || scatter(x, y) < u.powf(1.6) {
                continue;
            }
            let (dx, dy) = if left { (-sx, sy) } else { (sx, -sy) };
            let base = lerp(own(c.fg), FAINT, u * 0.75);
            let fg = if near < 1.6 { lerp(base, CYAN, (1.0 - u * 2.0).max(0.0)) } else { base };
            put(buf, a, (ax as i32 + dx, ay as i32 + dy), c, fg);
        }
        if t < HOLD {
            blade(buf, a, reach, if t < CUT { 1.0 } else { 1.0 - (t - CUT) / (HOLD - CUT) }, cut_x);
        }
    })
}

/// The blade's `╱` streak across the whole area, drawn up to `reach` (0 → 1
/// from the bottom), at brightness `glow`, on blank cells only. `cut_x`
/// gives the cut's column at a row, both on screen.
fn blade(buf: &mut Buffer, a: Rect, reach: f32, glow: f32, cut_x: impl Fn(f32) -> f32) {
    for y in a.y..a.bottom() {
        let since = reach * a.height as f32 - (a.bottom() - y) as f32;
        let x = cut_x(y as f32).floor();
        if since < 0.0 || x < a.x as f32 || x >= a.right() as f32 {
            continue;
        }
        let fade = (1.0 - since / 4.0).max(0.25).min(glow.max(0.0));
        if let Some(cell) = buf.cell_mut((x as u16, y)).filter(|c| c.symbol().trim().is_empty()) {
            cell.set_symbol("╱").set_fg(lerp(FAINT, WHITE, fade));
        }
    }
}
