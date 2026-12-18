//! Answering terminal queries the way a modern terminal (Ghostty-like)
//! would, so a program that probes capabilities doesn't sit on timeouts a real
//! terminal would never trigger. The design choice: unknown queries get no
//! reply, as from a terminal that doesn't support them.

/// The replies to the queries in `chunk`, an unfinished escape sequence
/// kept in `carry` for the next chunk; `screen` answers cursor and size.
pub(super) fn replies(carry: &mut Vec<u8>, chunk: &[u8], screen: &vt100::Screen) -> Vec<Vec<u8>> {
    let mut buf = std::mem::take(carry);
    buf.extend_from_slice(chunk);
    let mut replies: Vec<Vec<u8>> = Vec::new();
    let mut i = 0;
    let mut consumed = 0;
    while i < buf.len() {
        if buf[i] != 0x1b {
            i += 1;
            continue;
        }
        let rest = &buf[i..];
        // CSI ... final byte, or OSC ... BEL/ST
        let (len, reply): (usize, Option<Vec<u8>>) = if rest.starts_with(b"\x1b[") {
            match rest[2..].iter().position(|b| (0x40..=0x7e).contains(b)) {
                None => break, // incomplete: keep for the next chunk
                Some(p) => {
                    let body = &rest[2..2 + p];
                    let fin = rest[2 + p];
                    let r = match (body, fin) {
                        (b"6", b'n') => {
                            let (r, c) = screen.cursor_position();
                            Some(format!("\x1b[{};{}R", r + 1, c + 1).into_bytes())
                        }
                        (b"", b'c') | (b"0", b'c') => Some(b"\x1b[?62;22c".to_vec()),
                        (b">", b'c') | (b">0", b'c') => Some(b"\x1b[>1;10;0c".to_vec()),
                        (b">", b'q') | (b">0", b'q') => Some(b"\x1bP>|ghostty 1.2.0\x1b\\".to_vec()),
                        (b"?", b'u') => Some(b"\x1b[?0u".to_vec()),
                        (b"14", b't') => Some(b"\x1b[4;720;1200t".to_vec()),
                        (b"16", b't') => Some(b"\x1b[6;20;10t".to_vec()),
                        (b"18", b't') => {
                            let (rows, cols) = screen.size();
                            Some(format!("\x1b[8;{rows};{cols}t").into_bytes())
                        }
                        (body, b'p') if body.starts_with(b"?") && body.ends_with(b"$") => {
                            let mode = String::from_utf8_lossy(&body[1..body.len() - 1]).to_string();
                            Some(format!("\x1b[?{mode};2$y").into_bytes())
                        }
                        _ => None,
                    };
                    (2 + p + 1, r)
                }
            }
        } else if rest.starts_with(b"\x1b]") {
            let end = rest
                .iter()
                .position(|&b| b == 0x07)
                .map(|p| (p, p + 1))
                .or_else(|| rest.windows(2).position(|w| w == b"\x1b\\").map(|p| (p, p + 2)));
            match end {
                None => break,
                Some((body_end, total)) => {
                    let body = &rest[2..body_end];
                    let r = match body {
                        b"10;?" => Some(b"\x1b]10;rgb:c0c0/caca/f5f5\x1b\\".to_vec()),
                        b"11;?" => Some(b"\x1b]11;rgb:1a1a/1b1b/2626\x1b\\".to_vec()),
                        b"12;?" => Some(b"\x1b]12;rgb:c0c0/caca/f5f5\x1b\\".to_vec()),
                        b if b.starts_with(b"4;") && b.ends_with(b";?") => {
                            let idx = String::from_utf8_lossy(&b[2..b.len() - 2]).to_string();
                            Some(format!("\x1b]4;{idx};rgb:8080/8080/8080\x1b\\").into_bytes())
                        }
                        _ => None,
                    };
                    (total, r)
                }
            }
        } else if rest.starts_with(b"\x1bP") {
            // DCS: XTGETTCAP (+q) — report the capability as unknown
            match rest.windows(2).position(|w| w == b"\x1b\\") {
                None => break,
                Some(p) => {
                    let body = &rest[2..p];
                    let r = body.starts_with(b"+q").then(|| b"\x1bP0+r\x1b\\".to_vec());
                    (p + 2, r)
                }
            }
        } else if rest.len() < 2 {
            break;
        } else {
            (1, None)
        };
        if let Some(r) = reply {
            replies.push(r);
        }
        i += len;
        consumed = i;
    }
    // keep an unfinished escape sequence for the next chunk
    let tail_from = if i < buf.len() && buf[i] == 0x1b { i } else { buf.len() };
    let _ = consumed;
    *carry = buf[tail_from..].to_vec();
    if carry.len() > 256 {
        carry.clear();
    }
    replies
}
