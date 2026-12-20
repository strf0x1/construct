//! Most text sits on the terminal background. Only short code spans, changed
//! rows and selected controls carry their own fill.

use ratatui::style::{Color, Modifier, Style};

pub const ACCENT: Color = Color::Rgb(122, 162, 247); // soft blue
pub const ACCENT2: Color = Color::Rgb(187, 154, 247); // lavender
pub const GREEN: Color = Color::Rgb(158, 206, 106);
pub const RED: Color = Color::Rgb(247, 118, 142);
pub const YELLOW: Color = Color::Rgb(224, 175, 104);
pub const CYAN: Color = Color::Rgb(125, 207, 255);
pub const ORANGE: Color = Color::Rgb(255, 158, 100);
pub const SOFT: Color = Color::Rgb(150, 158, 192); // a number among faint labels
pub const DIM: Color = Color::Rgb(110, 118, 150);
pub const FAINT: Color = Color::Rgb(70, 76, 102);
pub const CHIP_BG: Color = Color::Rgb(36, 40, 59);
/// Dark text on a filled attachment block (enough contrast on every palette fill).
pub const INK: Color = Color::Rgb(26, 27, 38);
pub const ADD_BG: Color = Color::Rgb(32, 49, 44);
pub const REMOVE_BG: Color = Color::Rgb(55, 35, 47);

/// Use the terminal's own colors when it advertises a light background.
/// No startup query, and an explicit opt-out for terminals without COLORFGBG.
pub fn code_fills() -> bool {
    static FILLS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FILLS.get_or_init(|| {
        let bg = std::env::var("COLORFGBG").unwrap_or_default();
        std::env::var_os("NO_COLOR").is_none()
            && std::env::var("CONSTRUCT_CODE_BG").as_deref() != Ok("off")
            && !matches!(bg.rsplit(';').next(), Some("7" | "15"))
    })
}

pub fn inline_code() -> Style {
    if code_fills() { Style::new().fg(ACCENT2).bg(CHIP_BG) } else { Style::new().add_modifier(Modifier::UNDERLINED) }
}

/// A permission panel's selected choice
/// (`prompt.rs`), and how `motion` finds that row in a drawn frame.
pub const SELECTED_BG: Color = Color::Rgb(44, 48, 72);
/// Keys are ignored for this long after a question panel appears (the local
/// one or a peer's), so the Enter or `y` someone was in the middle of typing
/// can't answer it (ADR 0016).
pub const GRACE: std::time::Duration = std::time::Duration::from_millis(450);

pub fn dim() -> Style {
    Style::new().fg(DIM)
}
pub fn faint() -> Style {
    Style::new().fg(FAINT)
}
pub fn accent() -> Style {
    Style::new().fg(ACCENT)
}
pub fn bold() -> Style {
    Style::new().add_modifier(Modifier::BOLD)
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

/// A highlight that sweeps across `text`: each char brightens as the
/// highlight passes. `phase` is seconds since the animation started.
pub fn shimmer(text: &str, phase: f32, base: Color, hi: Color) -> Vec<ratatui::text::Span<'static>> {
    let n = text.chars().count().max(1) as f32;
    let period = 1.6f32;
    let pos = ((phase % period) / period) * (n + 8.0) - 4.0;
    text.chars()
        .enumerate()
        .map(|(i, c)| {
            let d = (i as f32 - pos).abs();
            let t = (1.0 - d / 4.0).max(0.0);
            ratatui::text::Span::styled(c.to_string(), Style::new().fg(lerp(base, hi, t * t)))
        })
        .collect()
}

pub const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub fn spinner(phase: f32) -> &'static str {
    SPINNER[((phase * 12.0) as usize) % SPINNER.len()]
}

/// A slow breathing pulse between two colors, for idle-but-alive states.
pub fn pulse(phase: f32, a: Color, b: Color) -> Color {
    let t = (phase * std::f32::consts::PI / 1.2).sin() * 0.5 + 0.5;
    lerp(a, b, t)
}
