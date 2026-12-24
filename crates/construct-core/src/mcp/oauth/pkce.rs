//! PKCE (RFC 7636) and URL helpers for OAuth 2.1. The design choice:
//! randomness comes from `/dev/urandom` and encoding reuses `crate::base64`,
//! so no new dependency is needed for S256 challenges.

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::io::Read;

/// Base64url without padding (RFC 4648 §5).
pub fn base64url_no_pad(bytes: &[u8]) -> String {
    crate::base64::encode(bytes).replace('+', "-").replace('/', "_").trim_end_matches('=').to_string()
}

/// Random bytes from `/dev/urandom`, encoded base64url without padding.
pub fn random_token(num_bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; num_bytes];
    let mut f = std::fs::File::open("/dev/urandom").context("opening /dev/urandom")?;
    f.read_exact(&mut buf).context("reading /dev/urandom")?;
    Ok(base64url_no_pad(&buf))
}

/// PKCE S256 code challenge for a verifier.
pub fn code_challenge_s256(verifier: &str) -> String {
    base64url_no_pad(&Sha256::digest(verifier.as_bytes()))
}

/// Percent-encode per RFC 3986: unreserved bytes verbatim, others `%XX`.
pub fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Decode `+` as space and `%XX`; invalid escapes are kept verbatim.
pub fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parse a query string into ordered `(key, value)` pairs.
pub fn parse_query(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (url_decode(k), url_decode(v))
        })
        .collect()
}

/// Encode pairs as an `application/x-www-form-urlencoded` body / query.
pub fn form_encode(pairs: &[(&str, &str)]) -> String {
    pairs.iter().map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v))).collect::<Vec<_>>().join("&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc7636_appendix_b_vector() {
        assert_eq!(
            code_challenge_s256("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn random_token_is_unpadded_unreserved() {
        let t = random_token(32).unwrap();
        assert_eq!(t.len(), 43);
        assert!(t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')));
    }

    #[test]
    fn encode_decode_round_trip() {
        let s = "a b&c=d+é";
        assert_eq!(url_decode(&url_encode(s)), s);
        assert_eq!(url_decode("a+b%2Fc%zz"), "a b/c%zz");
        assert_eq!(
            parse_query("a=1&b=hello%20world&c"),
            [("a".into(), "1".into()), ("b".into(), "hello world".into()), ("c".into(), "".into())]
        );
        assert_eq!(form_encode(&[("a", "1 2"), ("b", "x&y")]), "a=1%202&b=x%26y");
    }
}
