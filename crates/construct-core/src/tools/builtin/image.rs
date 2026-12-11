//! Recognizing an image file by its first bytes, so `read` can describe it
//! rather than refuse it as binary, and deciding whether its pixels go to the
//! model. A front end that draws the file reads it itself from the path in
//! the result's data; the model gets the bytes only when it sees images and
//! the file is a format and size every provider takes (ADR 0085).

use serde_json::{Value, json};
use std::path::Path;

/// The one format a front end draws (kitty takes PNG as it is, ADR 0084).
pub(super) const DRAWN: &str = "image/png";

/// Formats a model is sent. Not WebP: llama.cpp's loader cannot read it.
const SENT: [&str; 3] = ["image/png", "image/jpeg", "image/gif"];

/// The largest image a model is sent (Anthropic's per-image limit).
const ATTACH_MAX: usize = 5 << 20;

/// An image format and, when its header says so cheaply, its pixel size.
#[derive(Debug, PartialEq)]
pub(super) struct Sniffed {
    pub(super) mime: &'static str,
    pub(super) size: Option<(u32, u32)>,
}

/// The image `bytes` start, if they are one.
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
        return Some(Sniffed { mime: "image/jpeg", size: jpeg_size(bytes) });
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        return Some(Sniffed { mime: "image/webp", size: None });
    }
    None
}

/// A JPEG's size, from its first start-of-frame segment.
fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let be16 = |at: usize| Some(u32::from(u16::from_be_bytes(bytes.get(at..at + 2)?.try_into().ok()?)));
    let mut at = 2;
    loop {
        if *bytes.get(at)? != 0xFF {
            return None;
        }
        let marker = *bytes.get(at + 1)?;
        // SOF0..SOF15, less DHT (C4), JPG (C8) and DAC (CC).
        if (0xC0..=0xCF).contains(&marker) && ![0xC4, 0xC8, 0xCC].contains(&marker) {
            return Some((be16(at + 7)?, be16(at + 5)?));
        }
        at += 2 + be16(at + 2)? as usize;
    }
}

/// Whether an image's pixels go to the model, and if not, why.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Attach {
    Sent,
    /// The model sees no images.
    Off,
    TooBig,
    Unsupported,
}

impl Attach {
    pub(super) fn decide(img: &Sniffed, len: usize, sees: bool) -> Self {
        match () {
            _ if !sees => Self::Off,
            _ if !SENT.contains(&img.mime) => Self::Unsupported,
            _ if len > ATTACH_MAX => Self::TooBig,
            _ => Self::Sent,
        }
    }
}

/// What `read` says about an image, and its data: path, format and size.
pub(super) fn describe(path: &Path, len: usize, img: &Sniffed, shown: bool, attach: Attach) -> (String, Value) {
    let kind = img.mime.trim_start_matches("image/").to_uppercase();
    let size = img.size.map(|(w, h)| format!(", {w}×{h}")).unwrap_or_default();
    let head = format!("{} is a {kind} image ({len} bytes{size})", path.display());
    let user = if shown { " It is shown to the user in their terminal." } else { "" };
    let text = match attach {
        Attach::Sent => format!("{head}.{user} It is attached below for you to see."),
        Attach::TooBig => {
            format!(
                "{head}.{user} It is over {} MB, too big to attach; its pixels are not sent to you.",
                ATTACH_MAX >> 20
            )
        }
        Attach::Unsupported => format!("{head}.{user} {kind} images are not attached; its pixels are not sent to you."),
        Attach::Off if shown => format!("{head}.{user} Its pixels are not sent to you."),
        Attach::Off => format!("{head}; its pixels are not sent to the model."),
    };
    let mut data = json!({ "path": path.display().to_string(), "mime": img.mime, "bytes": len, "attached": attach == Attach::Sent });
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
    fn a_jpeg_gives_its_size_from_its_frame_header() {
        // SOI, an APP0 segment of 4 bytes, then SOF0: length, precision, height 480, width 640.
        let jpeg = [0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0, 0xFF, 0xC0, 0, 17, 8, 0x01, 0xE0, 0x02, 0x80];
        assert_eq!(sniff(&jpeg).and_then(|s| s.size), Some((640, 480)));
        assert_eq!(jpeg_size(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 200]), None, "a cut file has no size");
    }

    #[test]
    fn only_a_model_that_sees_gets_formats_it_can_read_at_sizes_it_takes() {
        let png = Sniffed { mime: "image/png", size: None };
        assert_eq!(Attach::decide(&png, 10, false), Attach::Off);
        assert_eq!(Attach::decide(&png, 10, true), Attach::Sent);
        assert_eq!(Attach::decide(&png, ATTACH_MAX + 1, true), Attach::TooBig);
        assert_eq!(Attach::decide(&Sniffed { mime: "image/webp", size: None }, 10, true), Attach::Unsupported);
    }

    #[test]
    fn the_description_says_who_sees_the_image() {
        let img = Sniffed { mime: "image/png", size: Some((4, 2)) };
        let say = |shown, attach| describe(Path::new("/w/a.png"), 99, &img, shown, attach).0;
        assert_eq!(
            say(false, Attach::Off),
            "/w/a.png is a PNG image (99 bytes, 4×2); its pixels are not sent to the model."
        );
        assert_eq!(
            say(true, Attach::Off),
            "/w/a.png is a PNG image (99 bytes, 4×2). It is shown to the user in their terminal. Its pixels are not sent to you."
        );
        assert_eq!(
            say(false, Attach::Sent),
            "/w/a.png is a PNG image (99 bytes, 4×2). It is attached below for you to see."
        );
        assert!(say(true, Attach::Sent).contains("terminal. It is attached below"));
        assert!(say(false, Attach::TooBig).contains("over 5 MB, too big to attach"));
        let (_, data) = describe(Path::new("/w/a.png"), 99, &img, false, Attach::Sent);
        assert_eq!((data["image"]["width"].clone(), data["image"]["attached"].clone()), (json!(4), json!(true)));
        assert_eq!(data["image"]["path"], "/w/a.png");
    }
}
