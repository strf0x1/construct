//! Standard base64 (RFC 4648, padded), the one encoding the terminal's
//! graphics protocol, a provider's `data:` image URL, and the image blocks
//! of ACP prompts and MCP tool results all take. Hand written: a dozen lines
//! each way.

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// `bytes` as padded base64.
pub fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(n >> (18 - 6 * i)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// `text` as the bytes it encodes. None for anything outside the alphabet
/// (whitespace between chunks is skipped, `=` ends the data, and nothing may
/// follow it); the trailing partial group decodes without its padding check,
/// so a server that strips `=` still decodes.
pub fn decode(text: &str) -> Option<Vec<u8>> {
    let mut out: Vec<u8> = Vec::with_capacity(text.len().div_ceil(4) * 3);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    let mut padding = false;
    for &b in text.as_bytes() {
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            continue;
        }
        if b == b'=' {
            padding = true;
            continue;
        }
        if padding {
            return None;
        }
        let v = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_matches_the_rfc_vectors() {
        let cases =
            [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("foobar", "Zm9vYmFy")];
        for (raw, want) in cases {
            assert_eq!(encode(raw.as_bytes()), want);
        }
    }

    #[test]
    fn decode_round_trips_and_rejects_the_rest() {
        let big: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
        for raw in [&b""[..], b"f", b"fo", b"foo", b"foob", b"foobar", big.as_slice()] {
            assert_eq!(decode(&encode(raw)).as_deref(), Some(raw), "{raw:?}");
        }
        assert_eq!(decode("Zm9v YmFy").as_deref(), Some(&b"foobar"[..]), "chunk whitespace is skipped");
        assert_eq!(decode("Zm9vYmFy").as_deref(), Some(&b"foobar"[..]), "unpadded decodes");
        assert_eq!(decode("Zm9vYmF!"), None, "a character outside the alphabet");
        assert_eq!(decode("Zm9v=YmFy"), None, "data after padding");
    }
}
