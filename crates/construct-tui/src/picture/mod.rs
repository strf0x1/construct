//! Inline pictures in the transcript, through the kitty graphics protocol's
//! Unicode placeholders. The design choice: a picture is ordinary text cells
//! (U+10EEEE, its foreground color naming the image, combining marks naming
//! row and column), so ratatui's diffing, scrolling and clipping carry it
//! unchanged, and its pixels go to the terminal once, out of band, before a
//! frame. Support is read from the environment only (no terminal query
//! before the first frame); elsewhere a picture draws nothing and the tool
//! block looks as it always did.

mod diacritics;
mod kitty;
mod shield;

pub(crate) use shield::Shield;

use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use std::collections::HashMap;
use std::path::PathBuf;

/// Rows a picture may take at most.
const MAX_ROWS: u16 = 20;
/// Columns a picture is indented by under its tool line.
pub(crate) const INDENT: u16 = 4;
/// Files bigger than this are not sent to the terminal.
const MAX_BYTES: u64 = 16 << 20;
/// A cell's size when the terminal does not report one.
const DEFAULT_CELL: Cell = Cell { w: 9, h: 18 };

/// The terminal's cell size in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Cell {
    w: u16,
    h: u16,
}

/// A PNG to show: its file and pixel size, under a terminal image id.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Picture {
    id: u32,
    path: PathBuf,
    w: u32,
    h: u32,
}

impl Picture {
    /// The cell grid this picture takes in `width` columns: its natural size,
    /// shrunk (never grown) to fit beside the indent and under `MAX_ROWS`.
    pub(crate) fn grid(&self, cell: Cell, width: u16) -> (u16, u16) {
        let (cw, ch) = (f64::from(cell.w), f64::from(cell.h));
        let (w, h) = (f64::from(self.w.max(1)), f64::from(self.h.max(1)));
        let max_cols = f64::from(width.saturating_sub(INDENT).clamp(1, kitty::MAX_CELLS));
        let max_rows = f64::from(MAX_ROWS);
        let scale = (max_cols * cw / w).min(max_rows * ch / h).min(1.0);
        let cols = (w * scale / cw).ceil().clamp(1.0, max_cols) as u16;
        let rows = (h * scale / ch).ceil().clamp(1.0, max_rows) as u16;
        (cols, rows)
    }

    /// The placeholder lines that show this picture in `width` columns.
    pub(crate) fn lines(&self, cell: Cell, width: u16) -> Vec<Line<'static>> {
        let (cols, rows) = self.grid(cell, width);
        let (r, g, b) = kitty::id_color(self.id);
        let style = Style::new().fg(Color::Rgb(r, g, b));
        let indent = " ".repeat(usize::from(INDENT));
        (0..rows)
            .map(|row| {
                Line::from(vec![Span::raw(indent.clone()), Span::styled(kitty::placeholder_row(row, cols), style)])
            })
            .collect()
    }
}

/// The pictures this terminal has been sent and where they are placed.
#[derive(Default)]
pub(crate) struct Pictures {
    /// The cell size, when the terminal draws pictures at all.
    cell: Option<Cell>,
    next: u32,
    /// Image id → the grid its virtual placement has, once its data is sent.
    placed: HashMap<u32, (u16, u16)>,
}

impl Pictures {
    /// Pictures on when the environment names a terminal that draws kitty placeholders.
    pub(crate) fn from_env() -> Self {
        Self { cell: drawn().then(cell_size), ..Self::default() }
    }

    /// The cell size, when pictures are drawn.
    pub(crate) fn cell(&self) -> Option<Cell> {
        self.cell
    }

    /// Read the cell size again (the font may have changed with the window).
    pub(crate) fn refresh_cell(&mut self) {
        if self.cell.is_some() {
            self.cell = Some(cell_size());
        }
    }

    /// A picture for a tool's `{"image": {path, mime, width, height}}` result,
    /// when pictures are drawn and it is a PNG kitty can take as it is.
    pub(crate) fn picture(&mut self, data: &serde_json::Value) -> Option<Picture> {
        self.cell?;
        let img = data.get("image")?;
        if img.get("mime")?.as_str()? != "image/png" {
            return None;
        }
        let dim = |k| img.get(k)?.as_u64().and_then(|n| u32::try_from(n).ok()).filter(|&n| n > 0);
        let (w, h) = (dim("width")?, dim("height")?);
        let path = PathBuf::from(img.get("path")?.as_str()?);
        self.next = (self.next % 0xFF_FFFF) + 1; // ids name a 24-bit color, never 0
        Some(Picture { id: self.next, path, w, h })
    }

    /// The protocol bytes that make `pic` drawable at `width`: its data the
    /// first time, a new placement when its grid changed, nothing otherwise.
    /// `None` when its file cannot be sent; the caller drops the picture.
    pub(crate) fn sequences(&mut self, pic: &Picture, width: u16) -> Option<String> {
        let cell = self.cell?;
        let grid = pic.grid(cell, width);
        match self.placed.get(&pic.id) {
            Some(&g) if g == grid => Some(String::new()),
            Some(_) => {
                self.placed.insert(pic.id, grid);
                Some(kitty::unplace(pic.id) + &kitty::place(pic.id, grid.0, grid.1))
            }
            None => {
                let bytes = std::fs::metadata(&pic.path)
                    .ok()
                    .filter(|m| m.len() <= MAX_BYTES)
                    .and_then(|_| std::fs::read(&pic.path).ok())?;
                self.placed.insert(pic.id, grid);
                Some(kitty::transmit(pic.id, &bytes) + &kitty::place(pic.id, grid.0, grid.1))
            }
        }
    }
}

/// Whether this terminal draws pictures (the agent tells the model so).
pub(crate) fn drawn() -> bool {
    supported(|k| std::env::var(k).ok())
}

/// Whether the terminal draws kitty Unicode placeholders, from the
/// environment alone. `CONSTRUCT_IMAGES=kitty|off` decides outright.
fn supported(env: impl Fn(&str) -> Option<String>) -> bool {
    let set = |k| env(k).filter(|v| !v.is_empty());
    match set("CONSTRUCT_IMAGES").as_deref().map(str::to_ascii_lowercase).as_deref() {
        Some("kitty" | "on" | "1") => return true,
        Some(_) => return false,
        None => {}
    }
    // Colors off (crossterm then drops the color that names the image), or a
    // multiplexer between us and the terminal.
    if set("NO_COLOR").is_some() || set("TMUX").is_some() || set("STY").is_some() {
        return false;
    }
    match set("TERM_PROGRAM").map(|p| p.to_ascii_lowercase()) {
        Some(p) => matches!(p.as_str(), "ghostty" | "tern" | "rex" | "rio" | "kitty"),
        None => {
            set("KITTY_WINDOW_ID").is_some() || matches!(set("TERM").as_deref(), Some("xterm-kitty" | "xterm-ghostty"))
        }
    }
}

/// The cell size from the window's pixel size (an ioctl, not a terminal query).
fn cell_size() -> Cell {
    match crossterm::terminal::window_size() {
        Ok(s) if s.columns > 0 && s.rows > 0 && s.width >= s.columns && s.height >= s.rows => {
            Cell { w: s.width / s.columns, h: s.height / s.rows }
        }
        _ => DEFAULT_CELL,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |k| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
    }

    #[test]
    fn placeholder_terminals_are_on_and_the_rest_off() {
        assert!(supported(env(&[("TERM_PROGRAM", "tern"), ("TERM", "xterm-kitty")])));
        assert!(supported(env(&[("TERM_PROGRAM", "ghostty")])));
        assert!(supported(env(&[("TERM", "xterm-kitty")])), "kitty sets no TERM_PROGRAM");
        assert!(!supported(env(&[("TERM_PROGRAM", "WezTerm"), ("TERM", "xterm-kitty")])));
        assert!(!supported(env(&[("TERM", "xterm-256color")])));
        assert!(!supported(env(&[("TERM_PROGRAM", "ghostty"), ("TMUX", "/tmp/t,1,0")])));
        assert!(!supported(env(&[("TERM_PROGRAM", "ghostty"), ("NO_COLOR", "1")])));
        assert!(supported(env(&[("CONSTRUCT_IMAGES", "kitty"), ("TMUX", "x")])));
        assert!(!supported(env(&[("CONSTRUCT_IMAGES", "off"), ("TERM_PROGRAM", "ghostty")])));
    }

    #[test]
    fn a_picture_keeps_its_size_until_it_does_not_fit() {
        let cell = Cell { w: 10, h: 20 };
        let pic = |w, h| Picture { id: 1, path: PathBuf::new(), w, h };
        assert_eq!(pic(100, 100).grid(cell, 80), (10, 5));
        assert_eq!(pic(2000, 400).grid(cell, 80), (76, 8), "shrunk to the width beside the indent");
        assert_eq!(pic(100, 4000).grid(cell, 80), (1, MAX_ROWS), "shrunk to the row cap");
        assert_eq!(pic(100, 100).lines(cell, 80).len(), 5);
    }

    #[test]
    fn only_a_sized_png_becomes_a_picture_and_only_when_on() {
        let png = json!({ "image": { "path": "/a.png", "mime": "image/png", "width": 4, "height": 2 } });
        let jpeg = json!({ "image": { "path": "/a.jpg", "mime": "image/jpeg", "width": 4, "height": 2 } });
        let mut on = Pictures { cell: Some(DEFAULT_CELL), ..Pictures::default() };
        assert_eq!(on.picture(&png).map(|p| p.id), Some(1));
        assert_eq!(on.picture(&png).map(|p| p.id), Some(2));
        assert!(on.picture(&jpeg).is_none());
        assert!(Pictures::default().picture(&png).is_none());
    }

    #[test]
    fn data_goes_once_and_a_new_grid_moves_the_placement() {
        let dir = std::env::temp_dir().join(format!("construct-picture-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.png");
        std::fs::write(&path, b"png").unwrap();
        let mut p = Pictures { cell: Some(Cell { w: 10, h: 20 }), ..Pictures::default() };
        let pic = Picture { id: 3, path, w: 400, h: 100 };
        let first = p.sequences(&pic, 80).unwrap();
        assert!(first.contains("a=t,") && first.contains("c=40,r=5"));
        assert_eq!(p.sequences(&pic, 80).as_deref(), Some(""));
        let narrow = p.sequences(&pic, 24).unwrap();
        assert!(!narrow.contains("a=t,") && narrow.contains("a=d,d=i") && narrow.contains("c=20,r=3"));
        let gone = Picture { id: 4, path: dir.join("missing.png"), w: 1, h: 1 };
        assert!(p.sequences(&gone, 80).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
