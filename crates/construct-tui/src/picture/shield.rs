//! Keeping `motion` off a picture's cells. A placeholder's foreground color
//! is the image's id, so an effect that tints, fades or flashes it would point
//! the terminal at another image or none. The shield records the placeholder
//! cells after the transcript is drawn and puts back any an effect recolored;
//! a cell an effect replaced with something else stays replaced.

use super::kitty::PLACEHOLDER;
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect};

/// Placeholder cells as drawn, before any effect ran.
pub(crate) struct Shield(Vec<(Position, Cell)>);

impl Shield {
    /// Record the placeholder cells in `area`.
    pub(crate) fn capture(buf: &Buffer, area: Rect) -> Self {
        let area = area.intersection(buf.area);
        let cells = area
            .positions()
            .filter_map(|p| buf.cell(p).filter(|c| c.symbol().starts_with(PLACEHOLDER)).map(|c| (p, c.clone())))
            .collect();
        Self(cells)
    }

    /// Put back every recorded cell that still holds its placeholder.
    pub(crate) fn restore(&self, buf: &mut Buffer) {
        for (p, kept) in &self.0 {
            if let Some(cell) = buf.cell_mut(*p)
                && cell.symbol() == kept.symbol()
            {
                *cell = kept.clone();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;

    #[test]
    fn a_recolored_placeholder_is_put_back_and_a_replaced_one_is_not() {
        let area = Rect::new(0, 0, 3, 1);
        let mut buf = Buffer::empty(area);
        let id = format!("{PLACEHOLDER}\u{0305}\u{0305}");
        buf[(0, 0)].set_symbol(&id).set_fg(Color::Rgb(0, 0, 7));
        buf[(1, 0)].set_symbol(&id).set_fg(Color::Rgb(0, 0, 7));
        buf[(2, 0)].set_symbol("x");
        let shield = Shield::capture(&buf, area);
        buf[(0, 0)].set_fg(Color::Rgb(40, 40, 40)); // a fade
        buf[(1, 0)].set_symbol(" "); // a wipe
        buf[(2, 0)].set_fg(Color::Red);
        shield.restore(&mut buf);
        assert_eq!(buf[(0, 0)].fg, Color::Rgb(0, 0, 7));
        assert_eq!(buf[(1, 0)].symbol(), " ");
        assert_eq!(buf[(2, 0)].fg, Color::Red, "text cells are left to the effects");
    }
}
