//! Sub-cell pixels: a bitmap, and the two ways a cell shows them — half
//! blocks (1×2 per cell, square pixels) and braille (2×4 per cell, square
//! dots). Both are in every monospace font worth using and both are
//! foreground-only, so a logo made of them reads on any terminal background.

#[derive(Clone, Debug)]
pub(super) struct Bitmap {
    pub(super) w: usize,
    pub(super) h: usize,
    px: Vec<bool>,
}

impl Bitmap {
    fn new(w: usize, h: usize) -> Self {
        Self { w, h, px: vec![false; w * h] }
    }

    /// `#` is on, anything else off.
    pub(super) fn from_rows(rows: &[&str]) -> Self {
        let w = rows.iter().map(|r| r.chars().count()).max().unwrap_or(0);
        let mut b = Self::new(w, rows.len());
        for (y, r) in rows.iter().enumerate() {
            for (x, c) in r.chars().enumerate() {
                b.set(x, y, c == '#');
            }
        }
        b
    }

    pub(super) fn get(&self, x: isize, y: isize) -> bool {
        x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h && self.px[y as usize * self.w + x as usize]
    }

    fn set(&mut self, x: usize, y: usize, on: bool) {
        if x < self.w && y < self.h {
            self.px[y * self.w + x] = on;
        }
    }

    /// Glyphs side by side, `gap` empty columns apart.
    pub(super) fn hcat(parts: &[Bitmap], gap: usize) -> Self {
        let h = parts.iter().map(|p| p.h).max().unwrap_or(0);
        let w = parts.iter().map(|p| p.w).sum::<usize>() + gap * parts.len().saturating_sub(1);
        let mut out = Self::new(w, h);
        let mut x0 = 0;
        for p in parts {
            for y in 0..p.h {
                for x in 0..p.w {
                    out.set(x0 + x, y, p.get(x as isize, y as isize));
                }
            }
            x0 += p.w + gap;
        }
        out
    }

    /// Scale2x (EPX): twice the size with the diagonals rounded, so a pixel
    /// face becomes a smooth one rather than a blocky one.
    pub(super) fn scale2x(&self) -> Self {
        let mut out = Self::new(self.w * 2, self.h * 2);
        for y in 0..self.h as isize {
            for x in 0..self.w as isize {
                let p = self.get(x, y);
                let (a, b, c, d) = (self.get(x, y - 1), self.get(x + 1, y), self.get(x - 1, y), self.get(x, y + 1));
                let (ox, oy) = (x as usize * 2, y as usize * 2);
                out.set(ox, oy, if c == a && c != d && a != b { a } else { p });
                out.set(ox + 1, oy, if a == b && a != c && b != d { b } else { p });
                out.set(ox, oy + 1, if d == c && d != b && c != a { c } else { p });
                out.set(ox + 1, oy + 1, if b == d && b != a && d != c { d } else { p });
            }
        }
        out
    }
}

/// A half-block cell from its top and bottom pixels.
pub(super) fn half(top: bool, bot: bool) -> &'static str {
    match (top, bot) {
        (false, false) => " ",
        (true, false) => "▀",
        (false, true) => "▄",
        (true, true) => "█",
    }
}

/// The bit for dot (x, y) of a braille cell, x in 0..2, y in 0..4.
pub(super) fn braille_bit(x: usize, y: usize) -> u8 {
    const BITS: [[u8; 4]; 2] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];
    BITS[x & 1][y & 3]
}

/// A braille cell from its dots (a blank for none).
pub(super) fn braille(bits: u8) -> String {
    if bits == 0 { " ".into() } else { char::from_u32(0x2800 + u32::from(bits)).unwrap_or(' ').to_string() }
}

/// The dots of a braille cell; a blank is a cell with none, anything else
/// is not braille.
pub(super) fn braille_decode(sym: &str) -> Option<u8> {
    let c = sym.chars().next()?;
    match c as u32 {
        0x2800..=0x28ff => Some((c as u32 - 0x2800) as u8),
        0x20 => Some(0),
        _ => None,
    }
}

/// Rows of half-block cells for a bitmap, two pixel rows per cell row.
pub(super) fn to_half(b: &Bitmap) -> Vec<String> {
    (0..b.h.div_ceil(2) as isize)
        .map(|r| (0..b.w as isize).map(|x| half(b.get(x, 2 * r), b.get(x, 2 * r + 1))).collect())
        .collect()
}

/// Rows of braille cells for a bitmap, 2×4 dots per cell.
pub(super) fn to_braille(b: &Bitmap) -> Vec<String> {
    (0..b.h.div_ceil(4))
        .map(|r| {
            (0..b.w.div_ceil(2))
                .map(|c| {
                    let mut bits = 0u8;
                    for dy in 0..4 {
                        for dx in 0..2 {
                            if b.get((c * 2 + dx) as isize, (r * 4 + dy) as isize) {
                                bits |= braille_bit(dx, dy);
                            }
                        }
                    }
                    braille(bits)
                })
                .collect()
        })
        .collect()
}

/// A tiny deterministic RNG (xorshift): one seed, the same show.
#[derive(Clone)]
pub(super) struct Rng(u64);

impl Rng {
    pub(super) fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    /// Uniform in [0, 1).
    pub(super) fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn braille_round_trips_its_dots() {
        let b = Bitmap::from_rows(&["#.", ".#", "#.", ".#"]);
        let cells = to_braille(&b);
        assert_eq!(braille_decode(&cells[0]), Some(0x01 | 0x10 | 0x04 | 0x80));
        assert_eq!(braille_decode(" "), Some(0));
        assert_eq!(braille_decode("a"), None);
    }

    #[test]
    fn half_blocks_pair_pixel_rows() {
        let b = Bitmap::from_rows(&["#.#", ".##"]);
        assert_eq!(to_half(&b), vec!["▀▄█".to_string()]);
    }

    #[test]
    fn scale2x_rounds_a_diagonal() {
        let b = Bitmap::from_rows(&["#.", ".#"]).scale2x();
        assert!(b.get(1, 1) && b.get(2, 2), "the diagonal fills in");
        assert!(!b.get(3, 0) && !b.get(0, 3), "the far corners stay empty");
    }

    #[test]
    fn rng_is_uniform_enough_and_repeatable() {
        let (mut a, mut b) = (Rng::new(9), Rng::new(9));
        let xs: Vec<f32> = (0..1000).map(|_| a.next()).collect();
        assert!(xs.iter().all(|x| (0.0..1.0).contains(x)));
        assert!((xs.iter().sum::<f32>() / 1000.0 - 0.5).abs() < 0.05);
        assert_eq!(xs[7], (0..8).map(|_| b.next()).last().unwrap_or(-1.0));
    }
}
