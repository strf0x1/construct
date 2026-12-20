//! Keystone: the same idea as today (a geometric caps wordmark, three rows,
//! blue to lavender) redrawn in half-block pixels, so every stroke is solid
//! and the corners round off. The intro builds it like a printer lays a
//! part: layer by layer from the bottom, a bright head racing each pass.

use super::{TagFx, Title, Variant, gradient_rows, narrow};
use crate::{cut, font};
use crate::fx::{beam_reveal, cascade, rule_draw, rule_split, sheen};
use crate::pixels::{half, half_decode, to_half};
use crate::splash::{Part, Placed, tagline_fx};
use crate::theme::{ACCENT, CYAN, WHITE, lerp, own};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use tachyonfx::{Effect, Interpolation, fx};

pub const VARIANT: Variant =
    Variant { name: "keystone", takes: &["print", "rise", "beam", "drop", "drop + slice"], tag: TagFx::Beam, title, intro };

pub fn rows() -> Vec<String> {
    to_half(&font::word("CONSTRUCT", 1))
}

pub fn width() -> u16 {
    rows()[0].chars().count() as u16
}

fn title(w: u16) -> Title {
    if w < width() + 4 {
        return narrow();
    }
    Title { rows: gradient_rows(&rows(), false), width: width(), subs: vec![] }
}

fn intro(take: usize, p: &Placed) -> Vec<(Part, Effect)> {
    let sky = crate::splash::offset(p, Part::Sky);
    let halo = crate::splash::offset(p, Part::Halo);
    let (logo, follow) = match take {
        0 => (fx::sequence(&[print(1250), fx::sleep(60), sheen(620)]), 900),
        1 => (fx::sequence(&[rise(1000), fx::sleep(60), sheen(620)]), 650),
        2 => (fx::sequence(&[beam_reveal(850, CYAN), fx::sleep(80), sheen(680)]), 320),
        _ => (cut::drop(1000, sky, p.seed), 480),
    };
    let mut v = if take >= 3 {
        vec![(Part::Sky, logo), (Part::Title, fx::prolong_start(1000, sheen(620)))]
    } else {
        vec![(Part::Title, logo)]
    };
    if take == 4 {
        v.push((Part::Halo, fx::prolong_start(2100, cut::slice(1100, halo, p.seed))));
        v.push((Part::ClearTitle, fx::sleep(3200)));
    }
    v.extend(tagline_fx(p, follow));
    v.push((Part::Rule, fx::prolong_start(follow + 100, if take == 0 { rule_draw(520) } else { rule_split(520) })));
    v.push((Part::Rows, cascade(follow + 240, 550, ACCENT)));
    v.push((Part::Hints, cascade(follow + 420, 520, ACCENT)));
    v
}

/// The pixels of half-block cells in `a`: (on, color) per pixel, row-major,
/// two pixel rows per cell row.
pub fn read(buf: &Buffer, a: Rect) -> Vec<(bool, Color)> {
    let (w, h) = (a.width as usize, a.height as usize * 2);
    let mut px = vec![(false, Color::Reset); w * h];
    for cy in 0..a.height {
        for cx in 0..a.width {
            let cell = &buf[(a.x + cx, a.y + cy)];
            let (t, b) = half_decode(cell.symbol()).unwrap_or((false, false));
            let fg = own(cell.fg);
            px[(cy as usize * 2) * w + cx as usize] = (t, fg);
            px[(cy as usize * 2 + 1) * w + cx as usize] = (b, fg);
        }
    }
    px
}

/// Write pixels back as half blocks; each pixel carries a heat in 0..1 and
/// the cell takes its hottest pixel's glow over its own color.
pub fn write(buf: &mut Buffer, a: Rect, px: &[(bool, Color)], heat: &[f32]) {
    let w = a.width as usize;
    for cy in 0..a.height as usize {
        for cx in 0..w {
            let (i, j) = (cy * 2 * w + cx, (cy * 2 + 1) * w + cx);
            let (t, b) = (px[i].0, px[j].0);
            let base = if t { px[i].1 } else { px[j].1 };
            let hot = [(t, heat[i]), (b, heat[j])].iter().filter(|(on, _)| *on).map(|(_, h)| *h).fold(0.0, f32::max);
            let cell = &mut buf[(a.x + cx as u16, a.y + cy as u16)];
            cell.set_symbol(half(t, b));
            if t || b {
                cell.set_fg(glow(base, hot));
            }
        }
    }
}

/// Heat 1 is white-hot, cooling through cyan into the pixel's own color.
pub fn glow(base: Color, heat: f32) -> Color {
    if heat <= 0.0 {
        return base;
    }
    let h = heat.clamp(0.0, 1.0);
    if h > 0.6 { lerp(CYAN, WHITE, (h - 0.6) / 0.4) } else { lerp(base, CYAN, h / 0.6) }
}

/// Layers laid bottom to top, each pass serpentine like a print head, the
/// head itself a bright pixel that travels the gaps too.
fn print(ms: u32) -> Effect {
    fx::effect_fn_buf((), (ms, Interpolation::Linear), |_, ctx, buf| {
        let a = ctx.area;
        let (w, h) = (a.width as usize, a.height as usize * 2);
        if w == 0 || h == 0 {
            return;
        }
        let t = ctx.timer.alpha();
        let mut px = read(buf, a);
        let mut heat = vec![0.0f32; w * h];
        let cool = 22.0f32;
        let total = (w * h) as f32;
        let eased = 1.0 - (1.0 - t).powf(1.35);
        let head = eased * (total + cool);
        for py in 0..h {
            let layer = h - 1 - py;
            for x in 0..w {
                let along = if layer % 2 == 0 { x } else { w - 1 - x };
                let s = (layer * w + along) as f32;
                let age = head - s;
                let i = py * w + x;
                if age <= 0.0 || t == 0.0 {
                    px[i].0 = false;
                } else if px[i].0 && t < 1.0 {
                    heat[i] = (1.0 - age / cool).max(0.0);
                }
            }
        }
        if head < total && t > 0.0 {
            let s = head as usize;
            let layer = s / w;
            let along = s % w;
            let x = if layer % 2 == 0 { along } else { w - 1 - along };
            let i = (h - 1 - layer) * w + x;
            if !px[i].0 {
                px[i] = (true, lerp(ACCENT, WHITE, 0.4));
            }
            heat[i] = 1.0;
        }
        write(buf, a, &px, &heat);
    })
}

/// A diagonal front fills the letters from the bottom left, glowing at the
/// edge like poured light.
fn rise(ms: u32) -> Effect {
    fx::effect_fn_buf((), (ms, Interpolation::Linear), |_, ctx, buf| {
        let a = ctx.area;
        let (w, h) = (a.width as usize, a.height as usize * 2);
        if w == 0 || h == 0 {
            return;
        }
        let t = ctx.timer.alpha();
        let mut px = read(buf, a);
        let mut heat = vec![0.0f32; w * h];
        let slope = 3.2f32;
        let band = 9.0f32;
        let span = w as f32 + h as f32 * slope + band;
        let front = (1.0 - (1.0 - t).powi(2)) * span;
        for py in 0..h {
            for x in 0..w {
                let s = x as f32 + (h - 1 - py) as f32 * slope;
                let age = front - s;
                let i = py * w + x;
                if age <= 0.0 || t == 0.0 {
                    px[i].0 = false;
                } else if t < 1.0 {
                    heat[i] = (1.0 - age / band).max(0.0);
                }
            }
        }
        write(buf, a, &px, &heat);
    })
}
