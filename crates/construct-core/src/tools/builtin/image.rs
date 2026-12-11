//! Recognizing an image file by its first bytes, so `read` can describe it
//! rather than refuse it as binary. Only the header is read: the pixels never
//! reach the model, and a front end that can draw the file reads it itself
//! from the path in the result's data.

use serde_json::{Value, json};
use std::path::Path;

/// The one format a front end draws (kitty takes PNG as it is, ADR 0084).
pub(super) const DRAWN: &str = "image/png";

/// An image format and, when its header says so cheaply, its pixel size.
#[derive(Debug, PartialEq)]
pub(super) struct Sniffed {
    pub(super) mime: &'static str,
    pub(super) size: Option<(u32, u32)>,
}

/// The image `bytes` start like, if any.
pub(super) fn sniff(bytes: &[u8]) -> Option<Sniffed> {
    let be = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let le16 = |at: usize| Some(u32::from(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?)));
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let size = (bytes.get(12..16) == Some(b"IHDR")).then(|| be(16).zip(be(20))).flatten();
        return Some(Sniffed { mime: "image/png", size });
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(Sniffed { mime: "image/gif", size: le16(6).zip(le16(8)) });
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(Sniffed { mime: "image/jpeg", size: None });
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return Some(Sniffed { mime: "image/webp", size: None });
    }
    None
}

/// What the model reads for image `path` of `len` bytes, and the data a front
/// end draws it from. `shown`: the front end draws it, so the user sees it.
pub(super) fn describe(path: &Path, len: usize, img: &Sniffed, shown: bool) -> (String, Value) {
    let kind = img.mime.trim_start_matches("image/").to_uppercase();
    let size = img.size.map(|(w, h)| format!(", {w}×{h}")).unwrap_or_default();
    let head = format!("{} is a {kind} image ({len} bytes{size})", path.display());
    let text = if shown {
        format!("{head}. It is shown to the user in their terminal; its pixels are not sent to you.")
    } else {
        format!("{head}; its pixels are not sent to the model.")
    };
    let mut data = json!({ "path": path.display().to_string(), "mime": img.mime, "bytes": len });
    if let Some((w, h)) = img.size {
        data["width"] = json!(w);
        data["height"] = json!(h);
    }
    (text, json!({ "image": data }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_png_header_gives_its_size() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend(640u32.to_be_bytes());
        png.extend(480u32.to_be_bytes());
        assert_eq!(sniff(&png), Some(Sniffed { mime: "image/png", size: Some((640, 480)) }));
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n").map(|s| s.size), Some(None), "a cut header has no size");
    }

    #[test]
    fn other_formats_are_named_and_text_is_not_an_image() {
        assert_eq!(sniff(b"GIF89a\x02\x00\x03\x00").map(|s| (s.mime, s.size)), Some(("image/gif", Some((2, 3)))));
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0]).map(|s| s.mime), Some("image/jpeg"));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 ").map(|s| s.mime), Some("image/webp"));
        assert_eq!(sniff(b"fn main() {}"), None);
    }

    #[test]
    fn the_description_names_the_file_and_the_data_its_size() {
        let img = Sniffed { mime: "image/png", size: Some((4, 2)) };
        let (text, data) = describe(Path::new("/w/a.png"), 99, &img, false);
        assert_eq!(text, "/w/a.png is a PNG image (99 bytes, 4×2); its pixels are not sent to the model.");
        let (shown, _) = describe(Path::new("/w/a.png"), 99, &img, true);
        assert!(shown.contains("(99 bytes, 4×2). It is shown to the user in their terminal"), "{shown}");
        assert_eq!(data["image"]["width"], 4);
        assert_eq!(data["image"]["path"], "/w/a.png");
    }
}
