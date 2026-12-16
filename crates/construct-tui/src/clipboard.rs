//! Reading an image the user copied, to attach to a prompt (issue #490).
//!
//! The one choice to know: the clipboard is read once, on the key press, and
//! its raw pixels are encoded to a PNG here, so everything past this point sees
//! only a PNG or JPEG by reference (ADR 0085) — the same bytes a `read` of an
//! image file would store. A clipboard with no image, or one this system cannot
//! reach, is an error the caller turns into a toast.

use arboard::Clipboard;
use image::RgbaImage;

/// The image on the clipboard, as `(mime, bytes)`. `Err` is a reason for the
/// user: no image is there, or the clipboard is not reachable from here.
pub(crate) fn grab() -> Result<(String, Vec<u8>), String> {
    let mut ctx = Clipboard::new().map_err(|e| format!("the clipboard is not available: {e}"))?;
    let got = ctx.get_image().map_err(|e| match e {
        arboard::Error::ContentNotAvailable => "there is no image on the clipboard".to_string(),
        other => format!("the clipboard could not be read: {other}"),
    })?;
    let rgba = RgbaImage::from_raw(got.width as u32, got.height as u32, got.bytes.into_owned())
        .ok_or_else(|| "the clipboard image's size does not match its pixels".to_string())?;
    let mut out = std::io::Cursor::new(Vec::new());
    rgba.write_with_encoder(image::codecs::png::PngEncoder::new(&mut out))
        .map_err(|e| format!("encoding the clipboard image: {e}"))?;
    Ok(("image/png".into(), out.into_inner()))
}
