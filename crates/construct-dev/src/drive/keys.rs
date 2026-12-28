//! Named driver keys encoded as terminal input, shared by scripted and
//! interactive driver callers.

use anyhow::{Result, bail};

pub(super) fn encode(text: &str) -> Vec<u8> {
    let mut out = b"\x1b[200~".to_vec();
    out.extend_from_slice(text.as_bytes());
    out.extend_from_slice(b"\x1b[201~");
    out
}

pub(super) fn input(cmd: &str, rest: &str) -> Vec<u8> {
    let text = super::args::unquote(rest);
    if cmd == "paste" { encode(&text.replace("\\n", "\n")) } else { text.into_bytes() }
}

pub(super) fn bytes(name: &str) -> Result<Vec<u8>> {
    Ok(match name {
        "enter" => b"\r".to_vec(),
        "esc" => b"\x1b".to_vec(),
        "tab" => b"\t".to_vec(),
        "shift-tab" => b"\x1b[Z".to_vec(),
        "backspace" => b"\x7f".to_vec(),
        "up" => b"\x1b[A".to_vec(),
        "down" => b"\x1b[B".to_vec(),
        "right" => b"\x1b[C".to_vec(),
        "left" => b"\x1b[D".to_vec(),
        "home" => b"\x1b[H".to_vec(),
        "end" => b"\x1b[F".to_vec(),
        "alt-pgup" => b"\x1b[5;3~".to_vec(),
        "alt-pgdn" => b"\x1b[6;3~".to_vec(),
        "pgup" => b"\x1b[5~".to_vec(),
        "pgdn" => b"\x1b[6~".to_vec(),
        "alt-d" => b"\x1bd".to_vec(),
        "alt-o" => b"\x1bo".to_vec(),
        "alt-t" => b"\x1bt".to_vec(),
        "alt-enter" => b"\x1b\r".to_vec(),
        k if k.len() == 1 => vec![k.as_bytes()[0]],
        k if k.starts_with("ctrl-") && k.len() == 6 => {
            let c = k.as_bytes()[5].to_ascii_lowercase();
            vec![c - b'a' + 1]
        }
        other => bail!("unknown key {other}"),
    })
}

/// SGR left press and release at the first matching glyph. Use cell positions
/// so a wide glyph before the match cannot throw the click off.
pub(super) fn click(screen: &vt100::Screen, needle: &str) -> Result<Vec<u8>> {
    for r in 0..screen.size().0.get() {
        let cells = crate::style::row(screen, r);
        let text: String = cells.iter().map(|(s, _, _)| s.as_str()).collect();
        let Some(mut offset) = text.find(needle) else { continue };
        for (s, _, c) in cells {
            if offset < s.len() {
                let (x, y) = (c + 1, r + 1);
                return Ok(format!("\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m").into_bytes());
            }
            offset -= s.len();
        }
    }
    bail!("cannot click {needle:?}: not on screen")
}
