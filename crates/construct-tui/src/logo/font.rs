//! The keystone face: geometric 5×6 pixel capitals, drawn for one word.
//! Pixels are square (a half cell tall, a cell wide), so a one-pixel stroke
//! weighs the same across and down, and `▄▀` steps round the corners that
//! box-drawing pipes leave square. Only the letters of `CONSTRUCT` exist.

use super::pixels::{Bitmap, to_half};

fn glyph(c: char) -> [&'static str; 6] {
    match c {
        'C' => [".####", "#....", "#....", "#....", "#....", ".####"],
        'O' => [".###.", "#...#", "#...#", "#...#", "#...#", ".###."],
        'N' => ["#...#", "##..#", "#.#.#", "#.#.#", "#..##", "#...#"],
        'S' => [".####", "#....", ".###.", "....#", "....#", "####."],
        'T' => ["#####", "..#..", "..#..", "..#..", "..#..", "..#.."],
        'R' => ["####.", "#...#", "#...#", "####.", "#..#.", "#...#"],
        'U' => ["#...#", "#...#", "#...#", "#...#", "#...#", ".###."],
        _ => ["", "", "", "", "", ""],
    }
}

/// The wordmark as pixels, letters one pixel apart.
pub(super) fn wordmark() -> Bitmap {
    let parts: Vec<Bitmap> = "CONSTRUCT".chars().map(|c| Bitmap::from_rows(&glyph(c))).collect();
    Bitmap::hcat(&parts, 1)
}

/// The wordmark in half blocks: three rows, 53 columns.
pub(super) fn wordmark_half() -> Vec<String> {
    to_half(&wordmark())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wordmark_is_three_rows_of_fifty_three() {
        let rows = wordmark_half();
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| r.chars().count() == 53));
        assert_eq!(rows[0], "▄▀▀▀▀ ▄▀▀▀▄ █▄  █ ▄▀▀▀▀ ▀▀█▀▀ █▀▀▀▄ █   █ ▄▀▀▀▀ ▀▀█▀▀");
    }
}
