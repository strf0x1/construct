//! Moves that pick the whole logo up: it drops in from above and lands with
//! a bounce and a puff of dust, or a blade cuts it diagonally and the halves
//! slide apart along the cut and flicker out like a dying tube. Both work on
//! whatever cells the logo drew (half blocks, braille, a lockup), and both
//! move whole cells, so nothing depends on the glyphs.

use crate::pixels::{Rng, braille, braille_bit, braille_decode};
use crate::theme::{CYAN, DIM, FAINT, WHITE, lerp, own};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::Rect;
use tachyonfx::{Effect, Interpolation, fx};

/// Where the logo sits inside the effect's area: x, y, width, height.
pub type Off = (u16, u16, u16, u16);

/// The logo's cells, row-major, and blank them where they stand.
fn lift(buf: &mut Buffer, logo: Rect) -> Vec<Cell> {
    let mut cells = Vec::with_capacity(logo.area() as usize);
    for y in logo.y..logo.bottom() {
        for x in logo.x..logo.right() {
            cells.push(buf[(x, y)].clone());
            buf[(x, y)].set_symbol(" ");
        }
    }
    cells
}

/// Put one lifted cell down at (x, y) if it is inside `a` and lands on a
/// blank cell (never over text).
fn put(buf: &mut Buffer, a: Rect, x: i32, y: i32, c: &Cell, recolor: impl Fn(&Cell) -> ratatui::style::Color) {
    if c.symbol().trim().is_empty() || x < a.x as i32 || y < a.y as i32 || x >= a.right() as i32 || y >= a.bottom() as i32 {
        return;
    }
    let dst = &mut buf[(x as u16, y as u16)];
    if !dst.symbol().trim().is_empty() {
        return;
    }
    let fg = recolor(c);
    *dst = c.clone();
    dst.set_fg(fg);
}

/// The logo falls from above the area, accelerating, lands, bounces once and
/// kicks up dust along the line it landed on. A faint ghost trails the fall.
pub fn drop(ms: u32, off: Off, seed: u64) -> Effect {
    const FALL: f32 = 0.42;
    fx::effect_fn_buf(Rng::new(seed), (ms, Interpolation::Linear), move |rng, ctx, buf| {
        let a = ctx.area;
        let t = ctx.timer.alpha();
        if t >= 1.0 {
            return;
        }
        let logo = Rect::new(a.x + off.0, a.y + off.1, off.2, off.3).intersection(a);
        let cells = lift(buf, logo);
        let start = -((off.1 + off.3) as f32);
        // fall under gravity, then one small bounce
        let (dy, speed) = if t < FALL {
            let u = t / FALL;
            (start * (1.0 - u * u), u)
        } else {
            let v = ((t - FALL) / 0.16).min(1.0);
            (-(std::f32::consts::PI * v).sin() * 1.0, 0.0)
        };
        let dy = dy.round() as i32;
        let w = logo.width as usize;
        let landed = t >= FALL;
        let flash = if landed { (1.0 - (t - FALL) / 0.14).clamp(0.0, 1.0) } else { 0.0 };
        // a trail above the top edge while it falls fast: the top row smeared
        // upward, fading
        if speed > 0.3 {
            for back in 1..=2i32 {
                let k = 0.55 + 0.2 * back as f32;
                for (x, c) in cells.iter().take(w).enumerate() {
                    put(buf, a, logo.x as i32 + x as i32, logo.y as i32 + dy - back, c, |c| lerp(own(c.fg), FAINT, k));
                }
            }
        }
        for (i, c) in cells.iter().enumerate() {
            let (x, y) = ((i % w) as i32, (i / w) as i32);
            let bottom = y as u16 + 1 == logo.height;
            let hot = if bottom { flash } else { flash * 0.45 };
            put(buf, a, logo.x as i32 + x, logo.y as i32 + y + dy, c, |c| lerp(own(c.fg), WHITE, hot));
        }
        // dust: dots blown out sideways along the row under the logo
        let row = logo.bottom();
        if landed && row < a.bottom() {
            let d = ((t - FALL) / 0.4).min(1.0);
            let mut r = rng.clone();
            let mut bits = vec![0u8; a.width as usize];
            for _ in 0..34 {
                let (from, sp, up) = (r.next(), 0.4 + r.next() * 0.9, r.next());
                let dir = if from < 0.5 { -1.0 } else { 1.0 };
                let x0 = (logo.x - a.x) as f32 * 2.0 + from * w as f32 * 2.0;
                let x = x0 + dir * sp * 26.0 * (1.0 - (1.0 - d).powi(2));
                let y = (up * 2.0 + d * 3.0).min(3.0);
                if r.next() < d * 1.1 || x < 0.0 || x >= a.width as f32 * 2.0 {
                    continue;
                }
                bits[(x / 2.0) as usize] |= braille_bit(x as usize % 2, y as usize);
            }
            for (cx, b) in bits.iter().enumerate() {
                let cell = &mut buf[(a.x + cx as u16, row)];
                if *b != 0 && braille_decode(cell.symbol()).is_some() {
                    cell.set_symbol(&braille(*b)).set_fg(lerp(DIM, FAINT, d));
                }
            }
        }
    })
}

/// A blade streaks across the logo on a `/` diagonal; the halves slide
/// apart along the cut in opposite directions and flicker out. At the end
/// the logo is gone (the caller keeps it gone).
pub fn slice(ms: u32, off: Off, seed: u64) -> Effect {
    const CUT: f32 = 0.16; // the streak
    const HOLD: f32 = 0.24; // the cut glows before it parts
    fx::effect_fn_buf(Rng::new(seed), (ms, Interpolation::Linear), move |rng, ctx, buf| {
        let a = ctx.area;
        let t = ctx.timer.alpha();
        let logo = Rect::new(a.x + off.0, a.y + off.1, off.2, off.3).intersection(a);
        let cells = lift(buf, logo);
        if t >= 1.0 {
            return;
        }
        let w = logo.width as usize;
        let slant = 1.0f32; // one cell across per row up, so the `╱` glyphs join
        let mid_y = (logo.y - a.y) as f32 + logo.height as f32 / 2.0;
        let mid_x = (logo.x - a.x) as f32 + logo.width as f32 / 2.0;
        // the cut's x at row y (area-relative); the line runs bottom left to top right
        let cut_x = |y: f32| mid_x + (mid_y - y - 0.5) * slant;
        let left_of = |x: f32, y: f32| x + 0.5 < cut_x(y);
        if t < HOLD {
            // the halves are still together; the cut line burns across
            let reach = (t / CUT).min(1.0);
            for (i, c) in cells.iter().enumerate() {
                let (x, y) = ((i % w) as i32, (i / w) as i32);
                let (ax, ay) = ((logo.x - a.x) as f32 + x as f32, (logo.y - a.y) as f32 + y as f32);
                let near = (ax + 0.5 - cut_x(ay)).abs();
                let lit = (ay - (a.height as f32 - reach * a.height as f32)) >= 0.0;
                let k = if near < 1.6 && lit { 1.0 - near / 1.6 } else { 0.0 };
                put(buf, a, logo.x as i32 + x, logo.y as i32 + y, c, |c| lerp(own(c.fg), WHITE, k));
            }
            for row in 0..a.height {
                let ay = row as f32;
                let since = reach * a.height as f32 - (a.height as f32 - ay);
                if since < 0.0 {
                    continue;
                }
                let fade = if t < CUT { (1.0 - since / 4.0).max(0.25) } else { 1.0 - (t - CUT) / (HOLD - CUT) };
                let x = cut_x(ay).floor();
                if x < 0.0 || x >= a.width as f32 {
                    continue;
                }
                let cell = &mut buf[(a.x + x as u16, a.y + row)];
                if cell.symbol().trim().is_empty() {
                    cell.set_symbol("╱").set_fg(lerp(FAINT, WHITE, fade.max(0.0)));
                }
            }
            return;
        }
        // apart: each half slides along the cut, away from the other
        let u = (t - HOLD) / (1.0 - HOLD);
        let e = 1.0 - (1.0 - u).powi(3);
        // mostly sideways, a row of drift: the halves part, they don't fall
        let (sx, sy) = ((e * 12.0).round() as i32, (e * 1.2).round() as i32);
        // flicker: whole halves stutter, more often as they go; cells drop out
        let mut r = rng.clone();
        let _ = rng.next(); // a new pattern every frame
        let on = [r.next() > u * u * 0.9, r.next() > u * u * 0.9];
        for (i, c) in cells.iter().enumerate() {
            let (x, y) = ((i % w) as i32, (i / w) as i32);
            let (ax, ay) = ((logo.x - a.x) as f32 + x as f32, (logo.y - a.y) as f32 + y as f32);
            let left = left_of(ax, ay);
            if !on[usize::from(left)] || scatter(x as u16, y as u16) < u.powf(1.6) {
                continue;
            }
            let edge = (ax + 0.5 - cut_x(ay)).abs() < 1.6;
            let (dx, dy) = if left { (-sx, sy) } else { (sx, -sy) };
            let fade = u * 0.75;
            put(buf, a, logo.x as i32 + x + dx, logo.y as i32 + y + dy, c, |c| {
                let base = lerp(own(c.fg), FAINT, fade);
                if edge { lerp(base, CYAN, (1.0 - u * 2.0).max(0.0)) } else { base }
            });
        }
    })
}

/// A fixed pseudo-random threshold in [0, 1) per cell (construct's `scatter`).
fn scatter(x: u16, y: u16) -> f32 {
    let (x, y) = (u32::from(x) + 1, u32::from(y) + 1);
    let h = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(2_246_822_519)).wrapping_mul(3_266_489_917);
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// Text drops out cell by cell and stays out (the rest of the splash going
/// as the first turn starts).
pub fn vanish(ms: u32) -> Effect {
    fx::effect_fn_buf((), (ms, Interpolation::QuadIn), |_, ctx, buf| {
        let a = ctx.area;
        let t = ctx.timer.alpha();
        for y in a.y..a.bottom() {
            for x in a.x..a.right() {
                let k = scatter(x, y);
                let cell = &mut buf[(x, y)];
                if k < t {
                    cell.set_symbol(" ");
                } else if k < t + 0.15 {
                    cell.set_fg(lerp(own(cell.fg), FAINT, 0.7));
                }
            }
        }
    })
}
