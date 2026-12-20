//! A frame as an image, drawn exactly: half blocks as rectangles and braille
//! as dots (not left to whatever font the rasterizer picks), text in a
//! monospace font. For looking at frames and filmstrips without a terminal.

use crate::pixels::{braille_bit, braille_decode};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use std::fmt::Write;

const CW: f32 = 9.0;
const CH: f32 = 19.0;
const BG: &str = "#1a1b26";

fn hex(c: Color) -> String {
    match c {
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        _ => "#c0caf5".into(),
    }
}

/// `rows` of the buffer (a range of y), each frame stacked under a caption.
pub fn strip(frames: &[(String, Buffer)], rows: (u16, u16), cols: (u16, u16)) -> String {
    let (y0, y1) = rows;
    let (x0, x1) = cols;
    let fh = (y1 - y0) as f32 * CH + 22.0;
    let w = (x1 - x0) as f32 * CW;
    let mut s = String::new();
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{}"><rect width="100%" height="100%" fill="{BG}"/>"#,
        fh * frames.len() as f32
    );
    for (i, (label, buf)) in frames.iter().enumerate() {
        let oy = i as f32 * fh;
        let _ = write!(
            s,
            r##"<text x="6" y="{}" font-family="Menlo, monospace" font-size="12" fill="#565f89">{}</text>"##,
            oy + 15.0,
            esc(label)
        );
        cells(&mut s, buf, Rect::new(x0, y0, x1 - x0, y1 - y0), 0.0, oy + 22.0);
    }
    s.push_str("</svg>");
    s
}

pub fn frame(buf: &Buffer) -> String {
    let a = buf.area;
    let (w, h) = (a.width as f32 * CW, a.height as f32 * CH);
    let mut s = String::new();
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}"><rect width="100%" height="100%" fill="{BG}"/>"#
    );
    cells(&mut s, buf, a, 0.0, 0.0);
    s.push_str("</svg>");
    s
}

fn esc(t: &str) -> String {
    t.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn cells(s: &mut String, buf: &Buffer, r: Rect, ox: f32, oy: f32) {
    for y in r.y..r.bottom() {
        for x in r.x..r.right() {
            let c = &buf[(x, y)];
            let sym = c.symbol();
            if sym.trim().is_empty() {
                continue;
            }
            let (px, py) = (ox + (x - r.x) as f32 * CW, oy + (y - r.y) as f32 * CH);
            let fg = hex(c.fg);
            let rect = |s: &mut String, x: f32, y: f32, w: f32, h: f32| {
                let _ = write!(s, r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{fg}"/>"#);
            };
            match sym {
                "█" => rect(s, px, py, CW, CH),
                "▀" => rect(s, px, py, CW, CH / 2.0),
                "▄" => rect(s, px, py + CH / 2.0, CW, CH / 2.0),
                "▌" => rect(s, px, py, CW / 2.0, CH),
                "▐" => rect(s, px + CW / 2.0, py, CW / 2.0, CH),
                "▍" => rect(s, px + 1.0, py + 2.0, 2.5, CH - 4.0),
                "━" => rect(s, px, py + CH / 2.0 - 1.2, CW, 2.4),
                "─" => rect(s, px, py + CH / 2.0 - 0.5, CW, 1.0),
                _ => {
                    if let Some(bits) = braille_decode(sym).filter(|_| sym != " ") {
                        for dy in 0..4 {
                            for dx in 0..2 {
                                if bits & braille_bit(dx, dy) != 0 {
                                    let cx = px + CW * (0.27 + 0.46 * dx as f32);
                                    let cy = py + CH * (0.125 + 0.25 * dy as f32);
                                    let _ = write!(s, r#"<circle cx="{cx}" cy="{cy}" r="1.55" fill="{fg}"/>"#);
                                }
                            }
                        }
                    } else {
                        let weight = if c.modifier.contains(Modifier::BOLD) { "bold" } else { "normal" };
                        let _ = write!(
                            s,
                            r#"<text x="{px}" y="{}" font-family="Menlo, monospace" font-size="15" font-weight="{weight}" fill="{fg}" textLength="{CW}">{}</text>"#,
                            py + CH * 0.74,
                            esc(sym)
                        );
                    }
                }
            }
        }
    }
}
