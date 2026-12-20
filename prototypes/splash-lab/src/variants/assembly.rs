//! Assembly: the keystone letterforms doubled with Scale2x into a 10×12
//! braille dot matrix, so the word is made of ~900 points of light. The
//! intro is the name taken literally: the points start loose and construct
//! the word, each one flaring as it lands.

use super::{TagFx, Title, Variant, gradient_rows, narrow};
use crate::font;
use crate::fx::{cascade, rule_split, sheen};
use crate::pixels::{Rng, braille, braille_bit, braille_decode, to_braille};
use crate::splash::{Part, Placed, tagline_fx};
use crate::theme::{ACCENT, CYAN, DIM, FAINT, WHITE, lerp, own};
use ratatui::layout::Rect;
use ratatui::style::Color;
use tachyonfx::{Effect, Interpolation, fx};

pub const VARIANT: Variant =
    Variant { name: "assembly", takes: &["converge", "stream", "rain"], tag: TagFx::Decode, title, intro };

fn rows() -> Vec<String> {
    to_braille(&font::word("CONSTRUCT", 1).scale2x())
}

fn title(w: u16) -> Title {
    let rows = rows();
    let width = rows[0].chars().count() as u16;
    if w < width + 4 {
        return narrow();
    }
    Title { rows: gradient_rows(&rows, false), width, subs: vec![] }
}

fn intro(take: usize, p: &Placed) -> Vec<(Part, Effect)> {
    let title = p.get(Part::Title);
    let halo = p.get(Part::Halo);
    let off = (title.x - halo.x, title.y - halo.y, title.width, title.height);
    let ms = [1500, 1600, 1500][take.min(2)];
    let mut v = vec![
        (Part::Halo, swarm(ms, take, off, p.seed)),
        (Part::Title, fx::prolong_start(ms + 40, sheen(640))),
    ];
    v.extend(tagline_fx(p, 1000));
    v.push((Part::Rule, fx::prolong_start(1150, rule_split(560))));
    v.push((Part::Rows, cascade(1300, 550, ACCENT)));
    v.push((Part::Hints, cascade(1460, 520, ACCENT)));
    v
}

#[derive(Clone)]
struct Dot {
    /// Target and start, in dots relative to the halo.
    to: (f32, f32),
    from: (f32, f32),
    delay: f32,
    dur: f32,
    color: Color,
    /// A sideways bow in the path, in dots.
    bow: f32,
}

#[derive(Clone)]
struct Swarm {
    dots: Option<Vec<Dot>>,
    rng: Rng,
}

fn ease_out(u: f32) -> f32 {
    1.0 - (1.0 - u).powi(3)
}

/// Every lit dot of the logo flies in from somewhere and lands.
fn swarm(ms: u32, take: usize, (ox, oy, tw, th): (u16, u16, u16, u16), seed: u64) -> Effect {
    let state = Swarm { dots: None, rng: Rng::new(seed ^ 0x9e37_79b9) };
    fx::effect_fn_buf(state, (ms, Interpolation::Linear), move |s, ctx, buf| {
        let a = ctx.area;
        let logo = Rect::new(a.x + ox, a.y + oy, tw, th).intersection(a);
        let (hw, hh) = (a.width as f32 * 2.0, a.height as f32 * 4.0);
        if s.dots.is_none() {
            let mut dots = Vec::new();
            for cy in logo.y..logo.bottom() {
                for cx in logo.x..logo.right() {
                    let cell = &buf[(cx, cy)];
                    let Some(bits) = braille_decode(cell.symbol()) else { continue };
                    for dy in 0..4 {
                        for dx in 0..2 {
                            if bits & braille_bit(dx, dy) == 0 {
                                continue;
                            }
                            let to = (((cx - a.x) * 2 + dx as u16) as f32, ((cy - a.y) * 4 + dy as u16) as f32);
                            let r = &mut s.rng;
                            let along = (to.0 - ox as f32 * 2.0) / (tw as f32 * 2.0);
                            let (from, delay, dur, bow) = match take {
                                // loose all around, gathering in, left to right
                                0 => {
                                    let ang = r.next() * std::f32::consts::TAU;
                                    let rad = 10.0 + r.next() * 26.0;
                                    let from = (to.0 + ang.cos() * rad * 1.6, to.1 + ang.sin() * rad * 0.45);
                                    (from, along * 0.28 + r.next() * 0.18, 0.42 + r.next() * 0.12, (r.next() - 0.5) * 8.0)
                                }
                                // a stream pouring in from the left edge
                                1 => {
                                    let from = (-4.0 - r.next() * 20.0, hh * 0.5 + (r.next() - 0.5) * 6.0);
                                    (from, along * 0.5 + r.next() * 0.06, 0.38 + r.next() * 0.06, (r.next() - 0.5) * 14.0)
                                }
                                // falling from above, column by column
                                _ => {
                                    let from = (to.0 + (r.next() - 0.5) * 3.0, -6.0 - r.next() * 14.0);
                                    (from, along * 0.45 + r.next() * 0.2, 0.3 + r.next() * 0.05, 0.0)
                                }
                            };
                            dots.push(Dot { to, from, delay, dur, color: own(cell.fg), bow });
                        }
                    }
                }
            }
            s.dots = Some(dots);
        }
        let t = ctx.timer.alpha();
        let Some(dots) = &s.dots else { return };
        // clear the logo, then plot every dot where it is now
        for cy in logo.y..logo.bottom() {
            for cx in logo.x..logo.right() {
                buf[(cx, cy)].set_symbol(" ");
            }
        }
        let (cw, ch) = (a.width as usize, a.height as usize);
        let mut bits = vec![0u8; cw * ch];
        let mut color: Vec<Option<(Color, f32)>> = vec![None; cw * ch];
        for d in dots {
            let u = ((t - d.delay) / d.dur).clamp(0.0, 1.0);
            let (x, y, heat, base) = if u >= 1.0 || t >= 1.0 {
                let since = (t - d.delay - d.dur) / 0.07;
                (d.to.0, d.to.1, (1.0 - since).clamp(0.0, 1.0) * if t >= 1.0 { 0.0 } else { 0.8 }, d.color)
            } else {
                let e = match take {
                    2 => u * u,
                    _ => ease_out(u),
                };
                let (dx, dy) = (d.to.0 - d.from.0, d.to.1 - d.from.1);
                let len = (dx * dx + dy * dy).sqrt().max(1.0);
                let side = (std::f32::consts::PI * e).sin() * d.bow;
                let x = d.from.0 + dx * e - dy / len * side;
                let y = d.from.1 + dy * e + dx / len * side;
                let idle = if u <= 0.0 { lerp(FAINT, DIM, 0.3) } else { lerp(DIM, CYAN, e) };
                (x, y, 0.0, idle)
            };
            let (px, py) = (x.round(), y.round());
            if px < 0.0 || py < 0.0 || px >= hw || py >= hh {
                continue;
            }
            let (px, py) = (px as usize, py as usize);
            let (cx, cy) = (px / 2, py / 4);
            let cell = &buf[(a.x + cx as u16, a.y + cy as u16)];
            let inside = logo.contains((a.x + cx as u16, a.y + cy as u16).into());
            if !inside && braille_decode(cell.symbol()).is_none() {
                continue; // never draw over text
            }
            let k = cy * cw + cx;
            bits[k] |= braille_bit(px % 2, py % 4);
            let c = if heat > 0.0 { lerp(base, WHITE, heat) } else { base };
            let lum = heat + if u < 1.0 { 0.5 } else { 0.0 };
            if color[k].is_none_or(|(_, l)| lum >= l) {
                color[k] = Some((c, lum));
            }
        }
        for cy in 0..ch {
            for cx in 0..cw {
                let k = cy * cw + cx;
                if bits[k] == 0 {
                    continue;
                }
                let cell = &mut buf[(a.x + cx as u16, a.y + cy as u16)];
                let existing = braille_decode(cell.symbol()).unwrap_or(0);
                cell.set_symbol(&braille(existing | bits[k]));
                if let Some((c, _)) = color[k] {
                    cell.set_fg(c);
                }
            }
        }
    })
}
