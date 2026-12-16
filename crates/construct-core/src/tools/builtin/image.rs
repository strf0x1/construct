//! Recognizing an image file by its first bytes, so `read` can describe it
//! rather than refuse it as binary, and deciding whether its pixels go to the
//! model. A front end that draws the file reads it itself from the path in
//! the result's data; the model gets the bytes only when it sees images and
//! the file is a format and size every provider takes (ADR 0085). Bytes are
//! prepared here too: a picture too long-edged or too fat to send is scaled
//! down and re-encoded before it is stored (ADR 0085, issue #490).
//!
//! The tools own this, and the agent and the ACP server reuse it through
//! `crate::tools::image`: one decision about pixels, made in one place.

use serde_json::{Value, json};
use std::path::Path;

/// The one format a front end draws (kitty takes PNG as it is, ADR 0084).
pub(super) const DRAWN: &str = "image/png";

/// Formats a model is sent. Not WebP: llama.cpp's loader cannot read it.
const SENT: [&str; 3] = ["image/png", "image/jpeg", "image/gif"];

/// The largest image a model is sent (Anthropic's per-image limit).
pub(crate) const ATTACH_MAX: usize = 5 << 20;

/// The longest edge a picture is sent at. The same edge `llm::image` counts
/// tokens at: providers scale an image to about it, so sending a longer one
/// spends pixels and tokens a model never looks at.
const MAX_EDGE: u32 = 1568;

/// The quality a re-encoded JPEG is sent at.
const JPEG_QUALITY: u8 = 85;

/// An image format and, when its header says so cheaply, its pixel size.
#[derive(Debug, PartialEq)]
pub(crate) struct Sniffed {
    pub(crate) mime: &'static str,
    pub(crate) size: Option<(u32, u32)>,
}

/// The image `bytes` start, if they are one.
pub(crate) fn sniff(bytes: &[u8]) -> Option<Sniffed> {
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
pub(crate) enum Attach {
    Sent,
    /// The model sees no images.
    Off,
    TooBig,
    Unsupported,
}

impl Attach {
    pub(crate) fn decide(img: &Sniffed, len: usize, sees: bool) -> Self {
        match () {
            _ if !sees => Self::Off,
            _ if !SENT.contains(&img.mime) => Self::Unsupported,
            _ if len > ATTACH_MAX => Self::TooBig,
            _ => Self::Sent,
        }
    }
}

/// The bytes that will be stored and sent for an image: possibly the original
/// file, possibly a scaled re-encode of it, and what the stored picture
/// measures.
#[derive(Debug)]
pub(crate) struct Prepared {
    /// The bytes to store, in the format [`Sniffed::mime`] says.
    pub(crate) bytes: Vec<u8>,
    /// The dimensions of `bytes`, from its header.
    pub(crate) size: Option<(u32, u32)>,
    /// Whether the bytes were scaled and re-encoded rather than passed through.
    pub(crate) resized: bool,
}

impl Prepared {
    /// The bytes as they are: nothing was resized.
    pub(crate) fn as_is(bytes: Vec<u8>, size: Option<(u32, u32)>) -> Self {
        Self { bytes, size, resized: false }
    }
}

/// The bytes to store and send for `img`: a PNG or JPEG whose long edge is
/// over [`MAX_EDGE`], or a file over [`ATTACH_MAX`], is scaled to the edge
/// and re-encoded (PNG stays PNG, JPEG takes [`JPEG_QUALITY`]); a picture
/// that decodes smaller than it came, or that cannot be decoded, goes
/// through unchanged — the attach decision then says so by size. Only a
/// model that sees images needs prepared bytes; a model that sees none
/// takes the words either way and pays no decode.
pub(crate) fn prepare(bytes: Vec<u8>, img: &Sniffed) -> Prepared {
    let over = img.size.is_some_and(|(w, h)| w > MAX_EDGE || h > MAX_EDGE) || bytes.len() > ATTACH_MAX;
    let resizes = matches!(img.mime, "image/png" | "image/jpeg");
    if !over || !resizes {
        return Prepared::as_is(bytes, img.size);
    }
    let len = bytes.len();
    match shrink(&bytes, img.mime) {
        Some((small, size)) if small.len() < len => Prepared { bytes: small, size: Some(size), resized: true },
        _ => Prepared::as_is(bytes, img.size),
    }
}

/// Scale `bytes` so the long edge is [`MAX_EDGE`] and re-encode them. None
/// when the image already fits the edge, does not decode, or does not come
/// out smaller — a re-encode is worth its decode only when it saves bytes.
fn shrink(bytes: &[u8], mime: &str) -> Option<(Vec<u8>, (u32, u32))> {
    let img = image::load_from_memory(bytes).ok()?;
    let (w, h) = (img.width(), img.height());
    let long = w.max(h);
    if long <= MAX_EDGE {
        return None;
    }
    let scale = MAX_EDGE as f64 / long as f64;
    let edge = |e: u32| ((e as f64 * scale).round() as u32).max(1);
    let (nw, nh) = (edge(w), edge(h));
    let small = image::imageops::resize(&img, nw, nh, image::imageops::FilterType::CatmullRom);
    let mut out = std::io::Cursor::new(Vec::new());
    let encoded = match mime {
        "image/jpeg" => {
            small.write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY))
        }
        _ => small.write_with_encoder(image::codecs::png::PngEncoder::new(&mut out)),
    };
    if encoded.is_err() {
        return None;
    }
    Some((out.into_inner(), (nw, nh)))
}

/// What `read` says about an image, and its data: path, format and size.
/// `sent` is what actually went to the model, which after [`prepare`] can be
/// a scaled re-encode of the file: the words say so, and the data carries
/// the sent dimensions and length beside the file's.
pub(crate) fn describe(
    path: &Path,
    len: usize,
    img: &Sniffed,
    shown: bool,
    attach: Attach,
    sent: Option<&Prepared>,
) -> (String, Value) {
    let kind = img.mime.trim_start_matches("image/").to_uppercase();
    let size = img.size.map(|(w, h)| format!(", {w}×{h}")).unwrap_or_default();
    let head = format!("{} is a {kind} image ({len} bytes{size})", path.display());
    let user = if shown { " It is shown to the user in their terminal." } else { "" };
    let text = match (attach, sent) {
        (Attach::Sent, Some(p)) if p.resized => {
            let (w, h) = p.size.unwrap_or(img.size.unwrap_or((0, 0)));
            format!("{head}.{user} It is attached below for you to see, resized to {w}×{h} for sending.")
        }
        (Attach::Sent, _) => format!("{head}.{user} It is attached below for you to see."),
        (Attach::TooBig, _) => {
            format!(
                "{head}.{user} It is over {} MB, too big to attach; its pixels are not sent to you.",
                ATTACH_MAX >> 20
            )
        }
        (Attach::Unsupported, _) => {
            format!("{head}.{user} {kind} images are not attached; its pixels are not sent to you.")
        }
        (Attach::Off, _) if shown => format!("{head}.{user} Its pixels are not sent to you."),
        (Attach::Off, _) => format!("{head}; its pixels are not sent to the model."),
    };
    let mut data = json!({ "path": path.display().to_string(), "mime": img.mime, "bytes": len, "attached": attach == Attach::Sent });
    if let Some((w, h)) = img.size {
        data["width"] = json!(w);
        data["height"] = json!(h);
    }
    if let Some(p) = sent.filter(|p| attach == Attach::Sent && p.resized) {
        data["resized"] = json!(true);
        data["sent_bytes"] = json!(p.bytes.len());
        if let Some((w, h)) = p.size {
            data["sent_width"] = json!(w);
            data["sent_height"] = json!(h);
        }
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
        let say = |shown, attach| describe(Path::new("/w/a.png"), 99, &img, shown, attach, None).0;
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
        let (_, data) = describe(Path::new("/w/a.png"), 99, &img, false, Attach::Sent, None);
        assert_eq!((data["image"]["width"].clone(), data["image"]["attached"].clone()), (json!(4), json!(true)));
        assert_eq!(data["image"]["path"], "/w/a.png");
    }

    /// A lossless PNG of `w`×`h`, for the resize tests.
    fn png_bytes(w: u32, h: u32) -> Vec<u8> {
        let img = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(w, h, image::Rgba([1, 2, 3, 255])));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_with_encoder(image::codecs::png::PngEncoder::new(&mut out)).unwrap();
        out.into_inner()
    }

    #[test]
    fn a_long_edge_is_scaled_to_the_send_edge_and_a_fit_one_goes_through() {
        let small = png_bytes(640, 480);
        let sniffed = sniff(&small).unwrap();
        let p = prepare(small, &sniffed);
        assert!(!p.resized, "a picture that fits the edge is not re-encoded");
        assert_eq!(p.size, Some((640, 480)));
        assert!(shrink(&png_bytes(1568, 800), "image/png").is_none());

        let big = png_bytes(3136, 1568);
        let sniffed = sniff(&big).unwrap();
        let p = prepare(big, &sniffed);
        assert!(p.resized);
        assert_eq!(p.size, Some((1568, 784)));
        assert_eq!(sniff(&p.bytes).map(|s| s.size), Some(Some((1568, 784))));
    }

    #[test]
    fn only_png_and_jpeg_are_resized() {
        let gif = b"GIF89a\x02\x00\x03\x00".to_vec();
        let sniffed = sniff(&gif).unwrap();
        let p = prepare(gif, &sniffed);
        assert!(!p.resized, "a GIF's animation would be lost");
    }

    #[test]
    fn a_resized_description_says_so_and_carries_the_sent_dimensions() {
        let img = Sniffed { mime: "image/png", size: Some((3136, 1568)) };
        let sent = Prepared { bytes: vec![0; 1234], size: Some((1568, 784)), resized: true };
        let (text, value) = describe(Path::new("/w/big.png"), 9_000_000, &img, false, Attach::Sent, Some(&sent));
        assert!(text.ends_with("It is attached below for you to see, resized to 1568×784 for sending."), "{text}");
        let data = &value["image"];
        assert_eq!(data["bytes"], 9_000_000, "the file's own facts stay");
        assert_eq!(data["width"], 3136);
        assert_eq!(data["resized"], true);
        assert_eq!(data["sent_bytes"], 1234);
        assert_eq!(data["sent_width"], 1568);
        assert_eq!(data["sent_height"], 784);
    }
}
