//! The keystone letterforms: a geometric 5×6 pixel face drawn for one word.
//! Pixels are square (half a cell tall, one cell wide), so a one-pixel stroke
//! weighs the same across and down, and the `▄▀` steps round the corners
//! that box-drawing pipes leave square.

use crate::pixels::Bitmap;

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

/// `word` in the keystone face, letters `gap` pixels apart.
pub fn word(word: &str, gap: usize) -> Bitmap {
    let parts: Vec<Bitmap> = word.chars().map(|c| Bitmap::from_rows(&glyph(c))).collect();
    Bitmap::hcat(&parts, gap)
}
