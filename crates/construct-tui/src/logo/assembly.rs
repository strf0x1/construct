//! Assembly: the keystone letters doubled with Scale2x into a braille dot
//! matrix, so the word is ~900 points of light. The intro takes the name
//! literally: the points start loose across the splash and construct the
//! word, left to right, each flaring as it lands.

use super::follow::{Tagline, after};
use super::pixels::{Rng, braille, braille_bit, braille_decode, to_braille};
use super::{Art, Inset, Logo, Stage, font, gradient};
use crate::motion::splash::{HALO, TITLE};
use crate::motion::{WHITE, own, sheen};
use crate::theme::{CYAN, DIM, FAINT, lerp};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use tachyonfx::{Effect, Interpolation, fx};

pub(super) const LOGO: Logo = Logo { name: "assembly", art, intro, exit: None };

fn art(width: u16) -> Option<Art> {
    let rows = to_braille(&font::wordmark().scale2x());
    let w = rows.first().map_or(0, |r| r.chars().count()) as u16;
    (width >= w + 4).then(|| Art { rows: gradient(&rows, false), width: w, subs: vec![] })
}

fn intro(stage: &Stage) -> Vec<(usize, Effect)> {
    let mut v =
        vec![(HALO, swarm(1500, stage.title_in(HALO), stage.seed)), (TITLE, fx::prolong_start(1540, sheen(640)))];
    v.extend(after(1000, Tagline::Decode, true, stage.seed));
    v
}

/// One dot of the logo: where it lands and where it starts (in dots, from
/// the area's top left), when it leaves and how long it flies, its color,
/// and how far its path bows sideways.
#[derive(Clone)]
struct Dot {
    to: (f32, f32),
    from: (f32, f32),
    delay: f32,
    dur: f32,
    color: Color,
    bow: f32,
}

/// Every lit dot of the logo, read off the drawn cells, each given a loose
/// start around where it lands.
fn gather(buf: &Buffer, a: Rect, logo: Rect, rng: &mut Rng) -> Vec<Dot> {
    let mut dots = Vec::new();
    for p in logo.positions() {
        let cell = &buf[p];
        let bits = braille_decode(cell.symbol()).unwrap_or(0);
        for (dx, dy) in (0..4).flat_map(|dy| (0..2).map(move |dx| (dx, dy))) {
            if bits & braille_bit(dx, dy) == 0 {
                continue;
            }
            let to = (((p.x - a.x) * 2 + dx as u16) as f32, ((p.y - a.y) * 4 + dy as u16) as f32);
            let along = (to.0 - (logo.x - a.x) as f32 * 2.0) / (logo.width as f32 * 2.0);
            let (ang, rad) = (rng.next() * std::f32::consts::TAU, 10.0 + rng.next() * 26.0);
            dots.push(Dot {
                to,
                from: (to.0 + ang.cos() * rad * 1.6, to.1 + ang.sin() * rad * 0.45),
                delay: along * 0.28 + rng.next() * 0.18,
                dur: 0.42 + rng.next() * 0.12,
                color: own(cell.fg),
                bow: (rng.next() - 0.5) * 8.0,
            });
        }
    }
    dots
}

/// The dots converge on the logo. The area is the logo with a margin
/// around it (`title` says where the logo sits inside); dots fly over blank
/// cells only, never over text.
fn swarm(ms: u32, title: Inset, seed: u64) -> Effect {
    let state: (Option<Vec<Dot>>, Rng) = (None, Rng::new(seed ^ 0x9e37_79b9));
    fx::effect_fn_buf(state, (ms, Interpolation::Linear), move |(dots, rng), ctx, buf| {
        let (a, t) = (ctx.area, ctx.timer.alpha());
        let logo = title.rect(a);
        if t >= 1.0 || logo.is_empty() {
            return;
        }
        let dots = dots.get_or_insert_with(|| gather(buf, a, logo, rng));
        for p in logo.positions() {
            buf[p].set_symbol(" ");
        }
        let cw = a.width as usize;
        let mut cells: Vec<(u8, Option<(Color, f32)>)> = vec![(0, None); cw * a.height as usize];
        for d in dots.iter() {
            let u = ((t - d.delay) / d.dur).clamp(0.0, 1.0);
            let (x, y, fg, lum) = if u >= 1.0 {
                let flash = (1.0 - (t - d.delay - d.dur) / 0.07).clamp(0.0, 1.0) * 0.8;
                (d.to.0, d.to.1, lerp(d.color, WHITE, flash), flash)
            } else {
                let e = 1.0 - (1.0 - u).powi(3);
                let (dx, dy) = (d.to.0 - d.from.0, d.to.1 - d.from.1);
                let len = (dx * dx + dy * dy).sqrt().max(1.0);
                let side = (std::f32::consts::PI * e).sin() * d.bow;
                let fg = if u <= 0.0 { lerp(FAINT, DIM, 0.3) } else { lerp(DIM, CYAN, e) };
                (d.from.0 + dx * e - dy / len * side, d.from.1 + dy * e + dx / len * side, fg, 0.5)
            };
            let (px, py) = (x.round(), y.round());
            if px < 0.0 || py < 0.0 || px >= a.width as f32 * 2.0 || py >= a.height as f32 * 4.0 {
                continue;
            }
            let (px, py) = (px as usize, py as usize);
            let pos = (a.x + (px / 2) as u16, a.y + (py / 4) as u16);
            if !logo.contains(pos.into()) && braille_decode(buf[pos].symbol()).is_none() {
                continue; // never over text
            }
            let cell = &mut cells[(py / 4) * cw + px / 2];
            cell.0 |= braille_bit(px % 2, py % 4);
            if cell.1.is_none_or(|(_, l)| lum >= l) {
                cell.1 = Some((fg, lum));
            }
        }
        for (i, (bits, fg)) in cells.into_iter().enumerate().filter(|(_, c)| c.0 != 0) {
            let cell = &mut buf[(a.x + (i % cw) as u16, a.y + (i / cw) as u16)];
            let had = braille_decode(cell.symbol()).unwrap_or(0);
            cell.set_symbol(&braille(had | bits));
            if let Some((c, _)) = fg {
                cell.set_fg(c);
            }
        }
    })
}
