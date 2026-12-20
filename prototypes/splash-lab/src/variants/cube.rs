//! Cube: a lockup, an emblem beside the keystone wordmark. The emblem is a
//! real cube rendered into braille dots (lit from the upper left, the three
//! faces split by hairline seams); at rest it sits isometric, so its top face
//! is the ◆ construct already wears in the status bar. The intro spins it in
//! from edge-on and sets it down, then the wordmark beams in beside it.

use super::{TagFx, Title, Variant, narrow};
use crate::font;
use crate::fx::{beam_reveal, cascade, rule_draw, sheen};
use crate::pixels::{braille, braille_bit, to_half};
use crate::splash::{Part, Placed, tagline_fx};
use crate::theme::{ACCENT, ACCENT2, CYAN, DEEP, FAINT, WHITE, grad, lerp};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use tachyonfx::{Effect, Interpolation, fx};

pub const VARIANT: Variant =
    Variant { name: "cube", takes: &["spin", "wireframe", "beam"], tag: TagFx::Type, title, intro };

const EW: u16 = 9; // emblem cells
const EH: u16 = 5;
const GAP: u16 = 3;
const ISO_YAW: f32 = std::f32::consts::FRAC_PI_4;
const ISO_PITCH: f32 = 0.615_479_7; // atan(1/√2): the top face is a diamond

fn title(w: u16) -> Title {
    let word = to_half(&font::word("CONSTRUCT", 1));
    let ww = word[0].chars().count() as u16;
    let full = EW + GAP + ww;
    if w < full + 4 {
        return if w >= ww + 4 { (super::keystone::VARIANT.title)(w) } else { narrow() };
    }
    let cube = render(Pose::rest(), EW, EH);
    let mut rows = Vec::new();
    for r in 0..EH as usize {
        let mut spans: Vec<Span<'static>> = cube[r]
            .iter()
            .map(|(bits, c)| Span::styled(braille(*bits), Style::new().fg(c.unwrap_or(FAINT))))
            .collect();
        spans.push(Span::raw(" ".repeat(GAP as usize)));
        if (1..4).contains(&r) {
            let row = &word[r - 1];
            spans.extend(row.chars().enumerate().map(|(i, ch)| {
                Span::styled(ch.to_string(), Style::new().fg(grad(i as f32 / ww as f32)))
            }));
        }
        rows.push(Line::from(spans));
    }
    Title {
        rows,
        width: full,
        subs: vec![(Part::Emblem, Rect::new(0, 0, EW, EH)), (Part::Word, Rect::new(EW + GAP, 1, ww, 3))],
    }
}

fn intro(take: usize, p: &Placed) -> Vec<(Part, Effect)> {
    if p.get(Part::Emblem).is_empty() {
        return (super::keystone::VARIANT.intro)(2, p);
    }
    let (emblem, word_at) = match take {
        0 => (spin(1300, false), 820),
        1 => (spin(1700, true), 1250),
        _ => (fx::sequence(&[beam_reveal(500, CYAN)]), 260),
    };
    let mut v = vec![
        (Part::Emblem, emblem),
        (Part::Word, fx::prolong_start(word_at, beam_reveal(760, ACCENT2))),
        (Part::Title, fx::prolong_start(word_at + 820, sheen(700))),
    ];
    let follow = word_at + 260;
    v.extend(tagline_fx(p, follow));
    v.push((Part::Rule, fx::prolong_start(follow + 150, rule_draw(560))));
    v.push((Part::Rows, cascade(follow + 300, 550, ACCENT)));
    v.push((Part::Hints, cascade(follow + 460, 520, ACCENT)));
    v
}

#[derive(Clone, Copy)]
pub struct Pose {
    yaw: f32,
    pitch: f32,
    scale: f32,
    /// 0: edges only; 1: solid faces. Faces fill bottom to top in between.
    fill: f32,
    /// Brightness of the drawn edges, 0 for none.
    wire: f32,
    /// A white flash over the faces as it lands.
    flash: f32,
}

impl Pose {
    fn rest() -> Self {
        Pose { yaw: ISO_YAW, pitch: ISO_PITCH, scale: 1.0, fill: 1.0, wire: 0.0, flash: 0.0 }
    }
}

type V3 = (f32, f32, f32);

fn rotate((x, y, z): V3, yaw: f32, pitch: f32) -> V3 {
    let (sy, cy) = yaw.sin_cos();
    let (x, z) = (x * cy + z * sy, -x * sy + z * cy);
    let (sp, cp) = pitch.sin_cos();
    (x, y * cp - z * sp, y * sp + z * cp)
}

fn dot(a: V3, b: V3) -> f32 {
    a.0 * b.0 + a.1 * b.1 + a.2 * b.2
}

/// A face's color from how much light it catches: lavender on top, the
/// accent blue on the lit side, deep blue in shadow.
fn shade(b: f32) -> Color {
    if b < 0.25 {
        DEEP
    } else if b < 0.6 {
        lerp(DEEP, ACCENT, (b - 0.25) / 0.35)
    } else {
        lerp(ACCENT, ACCENT2, (b - 0.6) / 0.3)
    }
}

/// Distance from p to segment ab, in pixels.
fn seg_dist(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let l2 = (dx * dx + dy * dy).max(1e-6);
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l2).clamp(0.0, 1.0);
    let (qx, qy) = (a.0 + dx * t - p.0, a.1 + dy * t - p.1);
    (qx * qx + qy * qy).sqrt()
}

/// The cube in `w`×`h` braille cells: per cell its dots and color.
pub fn render(pose: Pose, w: u16, h: u16) -> Vec<Vec<(u8, Option<Color>)>> {
    let (pw, ph) = (w as f32 * 2.0, h as f32 * 4.0);
    let verts: Vec<V3> = (0..8)
        .map(|i| {
            let v = (if i & 1 > 0 { 1.0 } else { -1.0 }, if i & 2 > 0 { 1.0 } else { -1.0 }, if i & 4 > 0 { 1.0 } else { -1.0 });
            rotate(v, pose.yaw, pose.pitch)
        })
        .collect();
    // fit the resting cube's height to the box, then scale by the pose
    let s = (ph - 1.2) / (2.0 * 1.0f32.max(rest_half_height())) * pose.scale;
    let (cx, cy) = (pw / 2.0, ph / 2.0);
    let proj: Vec<(f32, f32)> = verts.iter().map(|v| (cx + v.0 * s, cy - v.1 * s)).collect();
    let light = {
        let l: V3 = (-0.6, 0.7, 0.6);
        let n = dot(l, l).sqrt();
        (l.0 / n, l.1 / n, l.2 / n)
    };
    // faces: axis, sign; corners in cyclic order
    let mut faces = Vec::new();
    for axis in 0..3 {
        for sign in [1.0f32, -1.0] {
            let bit = 1 << axis;
            let want = if sign > 0.0 { bit } else { 0 };
            let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
            let corner = |a: bool, b: bool| want | if a { 1 << u } else { 0 } | if b { 1 << v } else { 0 };
            let ring = [corner(false, false), corner(true, false), corner(true, true), corner(false, true)];
            let mut n = (0.0, 0.0, 0.0);
            match axis {
                0 => n.0 = sign,
                1 => n.1 = sign,
                _ => n.2 = sign,
            }
            let n = rotate(n, pose.yaw, pose.pitch);
            faces.push((ring, n));
        }
    }
    let visible: Vec<bool> = faces.iter().map(|(_, n)| n.2 > 0.02).collect();
    let shared = |a: usize, b: usize, skip: usize| {
        faces.iter().enumerate().any(|(j, (r, _))| j != skip && visible[j] && r.contains(&a) && r.contains(&b))
    };
    let (cw, ch) = (w as usize, h as usize);
    let mut bits = vec![vec![0u8; cw]; ch];
    let mut hits = vec![vec![[0u16; 6]; cw]; ch];
    let mut wires = vec![vec![0u16; cw]; ch];
    let face_col: Vec<Color> =
        faces.iter().map(|(_, n)| lerp(shade(0.15 + 0.85 * dot(*n, light).max(0.0)), WHITE, pose.flash)).collect();
    let edges: Vec<(usize, usize)> =
        (0..8).flat_map(|a| (0..3).map(move |k| (a, a ^ (1 << k)))).filter(|(a, b)| a < b).collect();
    let fill_line = ph * (1.0 - pose.fill) - 0.5;
    for py in 0..ph as usize {
        for px in 0..pw as usize {
            let p = (px as f32 + 0.5, py as f32 + 0.5);
            let (x, y) = (px / 2, py / 4);
            let bit = braille_bit(px % 2, py % 4);
            if pose.fill > 0.0 && p.1 >= fill_line {
                if let Some(fi) = face_at(&faces, &visible, &proj, p) {
                    let ring = faces[fi].0;
                    let seam = (0..4).any(|k| {
                        let (i, j) = (ring[k], ring[(k + 1) % 4]);
                        shared(i, j, fi) && seg_dist(p, proj[i], proj[j]) < 0.62
                    });
                    if !seam {
                        bits[y][x] |= bit;
                        hits[y][x][fi] += 1;
                        continue;
                    }
                }
            }
            if pose.wire > 0.0 {
                let near = |front: bool| {
                    edges.iter().any(|&(a, b)| front_edge(a, b, &visible) == front && seg_dist(p, proj[a], proj[b]) < 0.55)
                };
                if near(true) {
                    bits[y][x] |= bit;
                    wires[y][x] += 2;
                } else if near(false) {
                    bits[y][x] |= bit;
                    wires[y][x] |= 1;
                }
            }
        }
    }
    let wire_col = lerp(FAINT, lerp(CYAN, WHITE, 0.3), pose.wire);
    (0..ch)
        .map(|y| {
            (0..cw)
                .map(|x| {
                    if bits[y][x] == 0 {
                        return (0, None);
                    }
                    let best = (0..6).max_by_key(|&f| hits[y][x][f]).unwrap_or(0);
                    let on: u16 = hits[y][x].iter().sum();
                    let wire = wires[y][x];
                    let c = if wire >= 2 && wire > on {
                        wire_col
                    } else if wire == 1 && on == 0 {
                        lerp(FAINT, wire_col, 0.2)
                    } else {
                        face_col[best]
                    };
                    (bits[y][x], Some(c))
                })
                .collect()
        })
        .collect()
}

/// Whether edge `a`–`b` borders a face that faces the viewer. Faces are
/// indexed axis * 2, plus 1 for the negative side.
fn front_edge(a: usize, b: usize, visible: &[bool]) -> bool {
    let k = (a ^ b).trailing_zeros() as usize;
    (0..3).filter(|&j| j != k).any(|j| visible[j * 2 + usize::from(a & (1 << j) == 0)])
}

/// The visible face whose projection holds `p`, if any.
fn face_at(faces: &[([usize; 4], V3)], visible: &[bool], proj: &[(f32, f32)], p: (f32, f32)) -> Option<usize> {
    (0..faces.len()).find(|&fi| {
        if !visible[fi] {
            return false;
        }
        let q: Vec<(f32, f32)> = faces[fi].0.iter().map(|&i| proj[i]).collect();
        let side = |k: usize| {
            let (a, b) = (q[k], q[(k + 1) % 4]);
            (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
        };
        (0..4).all(|k| side(k) <= 0.0) || (0..4).all(|k| side(k) >= 0.0)
    })
}

/// Half the projected height of the cube at rest, in cube units.
fn rest_half_height() -> f32 {
    (0..8)
        .map(|i| {
            let v = (if i & 1 > 0 { 1.0 } else { -1.0 }, if i & 2 > 0 { 1.0 } else { -1.0 }, if i & 4 > 0 { 1.0 } else { -1.0 });
            rotate(v, ISO_YAW, ISO_PITCH).1.abs()
        })
        .fold(0.0, f32::max)
}

/// The cube turns in from edge-on and settles, with a little overshoot, into
/// its resting pose. With `wire`, it turns as a wireframe and fills solid
/// from the bottom once it is down.
fn spin(ms: u32, wire: bool) -> Effect {
    fx::effect_fn_buf((), (ms, Interpolation::Linear), move |_, ctx, buf| {
        let a = ctx.area;
        let t = ctx.timer.alpha();
        if t >= 1.0 {
            return;
        }
        let turn = if wire { (t / 0.72).min(1.0) } else { t };
        // ease out with a soft overshoot (back-out)
        let k = 1.4f32;
        let u = turn - 1.0;
        let e = 1.0 + (k + 1.0) * u * u * u + k * u * u;
        let settle = 1.0 - (1.0 - turn).powi(3);
        let pose = Pose {
            yaw: ISO_YAW - (1.0 - e) * std::f32::consts::PI * 1.5,
            pitch: ISO_PITCH * settle,
            scale: 0.62 + 0.38 * settle,
            fill: if wire { ((t - 0.72) / 0.22).clamp(0.0, 1.0) } else { 1.0 },
            wire: if wire { 1.0 - ((t - 0.85) / 0.15).clamp(0.0, 1.0) } else { 0.0 },
            flash: if wire { 0.0 } else { (1.0 - ((t - 0.86) / 0.14).abs() * 1.0).clamp(0.0, 1.0) * 0.55 },
        };
        let cells = render(pose, a.width, a.height);
        for (y, row) in cells.iter().enumerate() {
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
