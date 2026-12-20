//! construct's palette (crates/construct-tui/src/theme.rs and motion/mod.rs),
//! copied so the lab looks exactly like the real splash.

use ratatui::style::{Color, Style};

pub const ACCENT: Color = Color::Rgb(122, 162, 247); // soft blue
pub const ACCENT2: Color = Color::Rgb(187, 154, 247); // lavender
pub const CYAN: Color = Color::Rgb(125, 207, 255);
pub const SOFT: Color = Color::Rgb(150, 158, 192);
pub const DIM: Color = Color::Rgb(110, 118, 150);
pub const FAINT: Color = Color::Rgb(70, 76, 102);
pub const INK: Color = Color::Rgb(192, 202, 245);
pub const WHITE: Color = Color::Rgb(235, 238, 255);
/// Deeper than ACCENT: the shadowed face of the cube.
pub const DEEP: Color = Color::Rgb(72, 94, 168);

pub fn dim() -> Style {
    Style::new().fg(DIM)
}
pub fn faint() -> Style {
    Style::new().fg(FAINT)
}
pub fn accent() -> Style {
    Style::new().fg(ACCENT)
}

fn rgb(c: Color) -> (f32, f32, f32) {
    match c {
        Color::Rgb(r, g, b) => (r as f32, g as f32, b as f32),
        _ => (200.0, 200.0, 200.0),
    }
}

pub fn lerp(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let (ar, ag, ab) = rgb(a);
    let (br, bg, bb) = rgb(b);
    Color::Rgb((ar + (br - ar) * t) as u8, (ag + (bg - ag) * t) as u8, (ab + (bb - ab) * t) as u8)
}

/// The wordmark gradient, blue to lavender, at `t` in 0..1 across it.
pub fn grad(t: f32) -> Color {
    lerp(ACCENT, ACCENT2, t)
}

/// A cell's own color, or INK for a cell drawn in the terminal default.
pub fn own(c: Color) -> Color {
    if matches!(c, Color::Rgb(..)) { c } else { INK }
}
