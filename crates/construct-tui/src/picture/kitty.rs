//! Kitty graphics protocol encoders: send a PNG once under an id, give it a
//! virtual placement of `cols`×`rows` cells, and the placeholder cells that
//! show it. Every command is quiet (`q=2`): an answer from the terminal would
//! arrive on stdin as stray keys.

use super::diacritics::DIACRITICS;

/// The placeholder character; the terminal draws image cells in its place.
pub(crate) const PLACEHOLDER: char = '\u{10EEEE}';
/// Most rows or columns a placeholder grid can number.
pub(crate) const MAX_CELLS: u16 = DIACRITICS.len() as u16;
/// Base64 bytes per transmission chunk (the protocol's limit).
const CHUNK: usize = 4096;

fn apc(control: &str, payload: &str) -> String {
    if payload.is_empty() { format!("\x1b_G{control}\x1b\\") } else { format!("\x1b_G{control};{payload}\x1b\\") }
}

/// Send PNG `bytes` under image `id` without showing it, in protocol chunks.
pub(crate) fn transmit(id: u32, bytes: &[u8]) -> String {
    let data = construct_core::base64::encode(bytes);
    let chunks: Vec<&[u8]> = data.as_bytes().chunks(CHUNK).collect();
    let mut out = String::new();
    for (i, chunk) in chunks.iter().enumerate() {
        let more = u8::from(i + 1 < chunks.len());
        let control = if i == 0 { format!("a=t,f=100,q=2,i={id},m={more}") } else { format!("q=2,m={more}") };
        // base64 is ASCII, so the chunk is valid UTF-8.
        out.push_str(&apc(&control, &String::from_utf8_lossy(chunk)));
    }
    out
}

/// A virtual placement of image `id` fitted (aspect kept) into `cols`×`rows` cells.
pub(crate) fn place(id: u32, cols: u16, rows: u16) -> String {
    apc(&format!("a=p,U=1,q=2,i={id},c={cols},r={rows}"), "")
}

/// Remove every placement of image `id`, keeping its data.
pub(crate) fn unplace(id: u32) -> String {
    apc(&format!("a=d,d=i,q=2,i={id}"), "")
}

/// Row `row` of a `cols`-wide placeholder grid: each cell is the placeholder
/// with its row and column marks, so any slice of the row still resolves. The
/// image id rides in the foreground color, which the caller sets.
pub(crate) fn placeholder_row(row: u16, cols: u16) -> String {
    let r = DIACRITICS[usize::from(row.min(MAX_CELLS - 1))];
    (0..cols.min(MAX_CELLS)).flat_map(|c| [PLACEHOLDER, r, DIACRITICS[usize::from(c)]]).collect()
}

/// The 24-bit color that names image `id` (ids stay below 2^24).
pub(crate) fn id_color(id: u32) -> (u8, u8, u8) {
    ((id >> 16) as u8, (id >> 8) as u8, id as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_width::UnicodeWidthStr;

    #[test]
    fn a_big_image_goes_in_chunks_and_only_the_last_ends_it() {
        let s = transmit(7, &[0u8; 9000]);
        assert!(s.starts_with("\x1b_Ga=t,f=100,q=2,i=7,m=1;"));
        assert_eq!(s.matches("\x1b_G").count(), 3, "12000 base64 bytes in 4096-byte chunks");
        assert!(s.contains("\x1b_Gq=2,m=0;"));
        assert!(!transmit(7, b"png").contains("m=1"));
    }

    #[test]
    fn a_placeholder_cell_is_one_column_wide() {
        let row = placeholder_row(3, 5);
        assert_eq!(row.chars().count(), 15);
        assert_eq!(row.width(), 5, "ratatui lays cells out by this width");
        assert!(row.chars().nth(1) == Some(DIACRITICS[3]) && row.chars().nth(5) == Some(DIACRITICS[1]));
    }

    #[test]
    fn the_id_is_the_color() {
        assert_eq!(id_color(0x01_02_03), (1, 2, 3));
        assert_eq!(place(9, 4, 2), "\x1b_Ga=p,U=1,q=2,i=9,c=4,r=2\x1b\\");
    }
}
