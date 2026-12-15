//! A cube rendered into braille dots: eight corners rotated (a turn about
//! the vertical, then a tilt toward the viewer) and projected flat; faces
//! turned away are dropped, so the rest never overlap; each dot takes the
//! face it falls in, lit from the upper left, and dots on an edge two
//! visible faces share stay dark, which draws the seams. A cell has one
//! foreground color, so it takes the color of the face owning most of its
//! dots. Edges can be drawn too (a wireframe), the ones behind dimmed.

use super::super::pixels::braille_bit;
use crate::motion::WHITE;
use crate::theme::{ACCENT, ACCENT2, CYAN, FAINT, lerp};
use ratatui::style::Color;

/// Deeper than ACCENT: the face in shadow.
const DEEP: Color = Color::Rgb(72, 94, 168);
/// At rest the cube sits isometric: a quarter turn, tilted by atan(1/√2),
/// so its top face is a ◆.
pub(super) const ISO_YAW: f32 = std::f32::consts::FRAC_PI_4;
pub(super) const ISO_PITCH: f32 = 0.615_479_7;

#[derive(Clone, Copy)]
pub(super) struct Pose {
    pub(super) yaw: f32,
    pub(super) pitch: f32,
    /// Size, 1 at rest.
    pub(super) scale: f32,
    /// 0: edges only; 1: solid. Faces fill from the bottom in between.
    pub(super) fill: f32,
    /// How bright the edges are drawn, 0 for none.
    pub(super) wire: f32,
}

impl Pose {
    pub(super) const REST: Pose = Pose { yaw: ISO_YAW, pitch: ISO_PITCH, scale: 1.0, fill: 1.0, wire: 0.0 };
}

type V3 = (f32, f32, f32);

fn rotate((x, y, z): V3, yaw: f32, pitch: f32) -> V3 {
    let (sy, cy) = yaw.sin_cos();
    let (x, z) = (x * cy + z * sy, -x * sy + z * cy);
    let (sp, cp) = pitch.sin_cos();
    (x, y * cp - z * sp, y * sp + z * cp)
}

/// Corner `i` of the cube: bit 0 is x, bit 1 y, bit 2 z.
fn corner(i: usize) -> V3 {
    let s = |bit: usize| if i & bit > 0 { 1.0 } else { -1.0 };
    (s(1), s(2), s(4))
}

fn dot(a: V3, b: V3) -> f32 {
    a.0 * b.0 + a.1 * b.1 + a.2 * b.2
}

/// A face's color from the light it catches: lavender on top, the accent
/// blue on the lit side, deep blue in shadow.
fn shade(b: f32) -> Color {
    if b < 0.25 {
        DEEP
    } else if b < 0.6 {
        lerp(DEEP, ACCENT, (b - 0.25) / 0.35)
    } else {
        lerp(ACCENT, ACCENT2, (b - 0.6) / 0.3)
    }
}

/// Distance from p to segment ab.
fn seg_dist(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy).max(1e-6)).clamp(0.0, 1.0);
    ((a.0 + dx * t - p.0).powi(2) + (a.1 + dy * t - p.1).powi(2)).sqrt()
}

/// The six faces: corners in ring order, and the outward normal. Face
/// `axis * 2` is the positive side, `axis * 2 + 1` the negative.
fn faces() -> Vec<([usize; 4], V3)> {
    let mut out = Vec::new();
    for axis in 0..3 {
        for sign in [1.0f32, -1.0] {
            let want = if sign > 0.0 { 1 << axis } else { 0 };
            let (u, v) = (1 << ((axis + 1) % 3), 1 << ((axis + 2) % 3));
            let ring = [want, want | u, want | u | v, want | v];
            let n = match axis {
                0 => (sign, 0.0, 0.0),
                1 => (0.0, sign, 0.0),
                _ => (0.0, 0.0, sign),
            };
            out.push((ring, n));
        }
    }
    out
}

/// The cube in `w`×`h` braille cells: each cell's dots and its color.
pub(super) fn render(pose: Pose, w: u16, h: u16) -> Vec<Vec<(u8, Option<Color>)>> {
    let (pw, ph) = (w as f32 * 2.0, h as f32 * 4.0);
    let rest_half = (0..8).map(|i| rotate(corner(i), ISO_YAW, ISO_PITCH).1.abs()).fold(1.0, f32::max);
    let s = (ph - 1.2) / (2.0 * rest_half) * pose.scale;
    let proj: Vec<(f32, f32)> = (0..8)
        .map(|i| {
            let v = rotate(corner(i), pose.yaw, pose.pitch);
            (pw / 2.0 + v.0 * s, ph / 2.0 - v.1 * s)
        })
        .collect();
    let light = {
        let n = (0.36f32 + 0.49 + 0.36).sqrt();
        (-0.6 / n, 0.7 / n, 0.6 / n)
    };
    let faces: Vec<([usize; 4], V3)> =
        faces().into_iter().map(|(ring, n)| (ring, rotate(n, pose.yaw, pose.pitch))).collect();
    let visible: Vec<bool> = faces.iter().map(|(_, n)| n.2 > 0.02).collect();
    let color: Vec<Color> = faces.iter().map(|(_, n)| shade(0.15 + 0.85 * dot(*n, light).max(0.0))).collect();
    // an edge between two visible faces is a seam; one beside a visible face is in front
    let both = |a: usize, b: usize| {
        faces.iter().enumerate().filter(|(j, (r, _))| visible[*j] && r.contains(&a) && r.contains(&b)).count()
    };
    let edges: Vec<(usize, usize)> =
        (0..8).flat_map(|a| (0..3).map(move |k| (a, a ^ (1 << k)))).filter(|(a, b)| a < b).collect();
    let (cw, chh) = (w as usize, h as usize);
    let mut bits = vec![0u8; cw * chh];
    let mut hits = vec![[0u16; 6]; cw * chh];
    let mut wires = vec![0u16; cw * chh];
    let fill_line = ph * (1.0 - pose.fill) - 0.5;
    for py in 0..ph as usize {
        for px in 0..pw as usize {
            let p = (px as f32 + 0.5, py as f32 + 0.5);
            let (k, bit) = ((py / 4) * cw + px / 2, braille_bit(px % 2, py % 4));
            if pose.fill > 0.0
                && p.1 >= fill_line
                && let Some(fi) = face_at(&faces, &visible, &proj, p)
            {
                let ring = faces[fi].0;
                let seam = (0..4).any(|e| {
                    let (i, j) = (ring[e], ring[(e + 1) % 4]);
                    both(i, j) == 2 && seg_dist(p, proj[i], proj[j]) < 0.62
                });
                if !seam {
                    bits[k] |= bit;
                    hits[k][fi] += 1;
                    continue;
                }
            }
            if pose.wire > 0.0 {
                let near = |front: bool| {
                    edges.iter().any(|&(a, b)| (both(a, b) > 0) == front && seg_dist(p, proj[a], proj[b]) < 0.55)
                };
                if near(true) {
                    bits[k] |= bit;
                    wires[k] += 2;
                } else if near(false) {
                    bits[k] |= bit;
                    wires[k] |= 1;
                }
            }
        }
    }
    let wire_col = lerp(FAINT, lerp(CYAN, WHITE, 0.3), pose.wire);
    (0..chh)
        .map(|y| {
            (0..cw)
                .map(|x| {
                    let k = y * cw + x;
                    if bits[k] == 0 {
                        return (0, None);
                    }
                    let on: u16 = hits[k].iter().sum();
                    let best = (0..6).max_by_key(|&f| hits[k][f]).unwrap_or(0);
                    let c = match wires[k] {
                        n if n >= 2 && n > on => wire_col,
                        1 if on == 0 => lerp(FAINT, wire_col, 0.2),
                        _ => color[best],
                    };
                    (bits[k], Some(c))
                })
                .collect()
        })
        .collect()
}

/// The visible face whose projection holds `p`, if any.
fn face_at(faces: &[([usize; 4], V3)], visible: &[bool], proj: &[(f32, f32)], p: (f32, f32)) -> Option<usize> {
    (0..faces.len()).find(|&fi| {
        let q = faces[fi].0.map(|i| proj[i]);
        let side = |k: usize| {
            let (a, b) = (q[k], q[(k + 1) % 4]);
            (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
        };
        visible[fi] && ((0..4).all(|k| side(k) <= 0.0) || (0..4).all(|k| side(k) >= 0.0))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn at_rest_three_faces_show_split_by_seams() {
        let cells = render(Pose::REST, 9, 5);
        let colors: std::collections::HashSet<_> = cells.iter().flatten().filter_map(|(_, c)| *c).collect();
        assert!(colors.contains(&ACCENT2) || colors.iter().any(|c| *c != DEEP), "a lit top face");
        assert!(colors.contains(&DEEP), "a face in shadow");
        assert!(cells[0].iter().any(|(b, _)| *b != 0) && cells[4].iter().any(|(b, _)| *b != 0), "it fills its height");
        let full = cells.iter().flatten().filter(|(b, _)| *b == 0xff).count();
        let lit = cells.iter().flatten().filter(|(b, _)| *b != 0).count();
        assert!(full < lit, "seams leave some cells partly dark");
    }

    #[test]
    fn a_wireframe_draws_edges_only() {
        let wire = Pose { fill: 0.0, wire: 1.0, ..Pose::REST };
        let solid: usize = render(Pose::REST, 9, 5).iter().flatten().map(|(b, _)| b.count_ones() as usize).sum();
        let edges: usize = render(wire, 9, 5).iter().flatten().map(|(b, _)| b.count_ones() as usize).sum();
        assert!(edges > 0 && edges < solid, "{edges} edge dots against {solid} solid");
    }
}
