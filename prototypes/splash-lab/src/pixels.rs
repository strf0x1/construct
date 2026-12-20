//! Sub-cell pixels: a bitmap, and the two ways a terminal cell shows them —
//! half blocks (1×2 per cell, square pixels) and braille (2×4 per cell,
//! square dots). Both are in every monospace font worth using, and both are
//! foreground-only, so they read the same on any terminal background.

#[derive(Clone, Debug)]
pub struct Bitmap {
    pub w: usize,
    pub h: usize,
    px: Vec<bool>,
}

impl Bitmap {
    pub fn new(w: usize, h: usize) -> Self {
        Self { w, h, px: vec![false; w * h] }
    }

    /// `#` is on, anything else off.
    pub fn from_rows(rows: &[&str]) -> Self {
        let w = rows.iter().map(|r| r.chars().count()).max().unwrap_or(0);
        let mut b = Self::new(w, rows.len());
        for (y, r) in rows.iter().enumerate() {
            for (x, c) in r.chars().enumerate() {
                b.set(x, y, c == '#');
            }
        }
        b
    }

    pub fn get(&self, x: isize, y: isize) -> bool {
        x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h && self.px[y as usize * self.w + x as usize]
    }

    pub fn set(&mut self, x: usize, y: usize, on: bool) {
        if x < self.w && y < self.h {
            self.px[y * self.w + x] = on;
        }
    }

    /// Glyphs side by side with `gap` empty columns between them.
    pub fn hcat(parts: &[Bitmap], gap: usize) -> Self {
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

    /// Scale2x (EPX): doubles the bitmap and rounds its diagonals, so a
    /// pixel-font glyph becomes a smooth one at twice the size.
    pub fn scale2x(&self) -> Self {
        let mut out = Self::new(self.w * 2, self.h * 2);
        for y in 0..self.h as isize {
            for x in 0..self.w as isize {
                let p = self.get(x, y);
                let (a, b, c, d) = (self.get(x, y - 1), self.get(x + 1, y), self.get(x - 1, y), self.get(x, y + 1));
                let e0 = if c == a && c != d && a != b { a } else { p };
                let e1 = if a == b && a != c && b != d { b } else { p };
                let e2 = if d == c && d != b && c != a { c } else { p };
                let e3 = if b == d && b != a && d != c { d } else { p };
                let (ox, oy) = (x as usize * 2, y as usize * 2);
                out.set(ox, oy, e0);
                out.set(ox + 1, oy, e1);
                out.set(ox, oy + 1, e2);
                out.set(ox + 1, oy + 1, e3);
            }
        }
        out
    }
}

/// A half-block cell from its top and bottom pixels.
pub fn half(top: bool, bot: bool) -> &'static str {
    match (top, bot) {
        (false, false) => " ",
        (true, false) => "▀",
        (false, true) => "▄",
        (true, true) => "█",
    }
}

/// The top and bottom pixels a half-block cell shows, if it is one.
pub fn half_decode(sym: &str) -> Option<(bool, bool)> {
    match sym {
        " " => Some((false, false)),
        "▀" => Some((true, false)),
        "▄" => Some((false, true)),
        "█" => Some((true, true)),
        _ => None,
    }
}

/// The bit for dot (x, y) of a braille cell, x in 0..2, y in 0..4.
pub fn braille_bit(x: usize, y: usize) -> u8 {
    const BITS: [[u8; 4]; 2] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];
    BITS[x & 1][y & 3]
}

pub fn braille(bits: u8) -> String {
    if bits == 0 { " ".into() } else { char::from_u32(0x2800 + bits as u32).unwrap_or(' ').to_string() }
}

pub fn braille_decode(sym: &str) -> Option<u8> {
    let c = sym.chars().next()?;
    match c as u32 {
        0x2800..=0x28ff => Some((c as u32 - 0x2800) as u8),
        0x20 => Some(0),
        _ => None,
    }
}

/// Rows of half-block cells for a bitmap (two pixel rows per cell row).
pub fn to_half(b: &Bitmap) -> Vec<String> {
    (0..b.h.div_ceil(2))
        .map(|r| {
            (0..b.w).map(|x| half(b.get(x as isize, 2 * r as isize), b.get(x as isize, 2 * r as isize + 1))).collect()
        })
        .collect()
}

/// Rows of braille cells for a bitmap (2×4 dots per cell).
pub fn to_braille(b: &Bitmap) -> Vec<String> {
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

/// A tiny deterministic RNG (xorshift), so every replay is the same show.
#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }
    pub fn next(&mut self) -> f32 {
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
    fn braille_round_trips() {
        let b = Bitmap::from_rows(&["#.", ".#", "#.", ".#"]);
        let s = &to_braille(&b)[0];
        let bits = braille_decode(s).unwrap();
        assert_eq!(bits, 0x01 | 0x10 | 0x04 | 0x80);
    }
}
