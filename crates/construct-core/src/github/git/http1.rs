//! Minimal HTTP/1.1 reader and writer for the loopback Git Smart-HTTP proxy (#496).
//!
//! The design choice: zero new HTTP server dependencies in `construct-core`.
//! Handles the exact subset `git`'s libcurl client speaks: `GET`/`POST`,
//! `Expect: 100-continue`, `Content-Length`, and `Transfer-Encoding: chunked`,
//! with strict header and body caps.

use std::collections::BTreeMap;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

const MAX_HEADERS: usize = 64 * 1024;
/// Upper bound on one proxied Git HTTP request body (128 MiB).
pub const MAX_BODY: usize = 128 * 1024 * 1024;

pub struct HttpRequest {
    pub method: String,
    pub target: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

impl HttpRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(&name.to_ascii_lowercase()).map(String::as_str)
    }
}

/// Read one HTTP/1.1 request from `stream`, replying `100 Continue` immediately
/// when `Expect: 100-continue` is present so `git push` never stalls.
pub async fn read_request(stream: &mut TcpStream) -> Result<HttpRequest, String> {
    let mut reader = BufReader::new(stream);
    let mut req_line = String::new();
    let n = reader.read_line(&mut req_line).await.map_err(|e| format!("read request line: {e}"))?;
    if n == 0 {
        return Err("connection closed".into());
    }
    let mut parts = req_line.trim_end_matches(['\r', '\n']).split(' ');
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return Err("malformed request line".into());
    };
    let method = method.to_ascii_uppercase();
    let target = target.to_string();

    let mut headers = BTreeMap::new();
    let mut header_bytes = req_line.len();
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await.map_err(|e| format!("read header: {e}"))?;
        if n == 0 {
            return Err("truncated headers".into());
        }
        header_bytes += n;
        if header_bytes > MAX_HEADERS {
            return Err("headers too large".into());
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    if headers.get("expect").is_some_and(|v| v.eq_ignore_ascii_case("100-continue")) {
        reader.get_mut().write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await.map_err(|e| e.to_string())?;
        reader.get_mut().flush().await.map_err(|e| e.to_string())?;
    }

    let is_chunked = headers.get("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let body = if is_chunked {
        read_chunked(&mut reader).await?
    } else if let Some(raw) = headers.get("content-length") {
        let len: usize = raw.parse().map_err(|_| "invalid content-length".to_string())?;
        if len > MAX_BODY {
            return Err(format!("body exceeds {MAX_BODY} byte limit"));
        }
        let mut buf = vec![0u8; len];
        reader.read_exact(&mut buf).await.map_err(|e| format!("read body: {e}"))?;
        buf
    } else {
        Vec::new()
    };

    Ok(HttpRequest { method, target, headers, body })
}

async fn read_chunked<R: AsyncBufReadExt + AsyncReadExt + Unpin>(reader: &mut R) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let mut size_line = String::new();
        let n = reader.read_line(&mut size_line).await.map_err(|e| format!("read chunk size: {e}"))?;
        if n == 0 {
            return Err("unexpected EOF in chunked body".into());
        }
        let hex = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(hex, 16).map_err(|_| format!("bad chunk size {hex:?}"))?;
        if size == 0 {
            // Drain trailing headers/CRLF.
            loop {
                let mut trailer = String::new();
                if reader.read_line(&mut trailer).await.unwrap_or(0) == 0 || trailer.trim().is_empty() {
                    break;
                }
            }
            break;
        }
        if out.len() + size > MAX_BODY {
            return Err(format!("chunked body exceeds {MAX_BODY} byte limit"));
        }
        let start = out.len();
        out.resize(start + size, 0);
        reader.read_exact(&mut out[start..]).await.map_err(|e| format!("read chunk data: {e}"))?;
        let mut crlf = [0u8; 2];
        reader.read_exact(&mut crlf).await.map_err(|e| format!("read chunk crlf: {e}"))?;
    }
    Ok(out)
}

/// Write one HTTP/1.1 response with `Connection: close`.
pub async fn write_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    extra_headers: &[(&str, &str)],
    body: &[u8],
) -> Result<(), String> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        502 => "Bad Gateway",
        _ => "Status",
    };
    let mut head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await.map_err(|e| e.to_string())?;
    stream.write_all(body).await.map_err(|e| e.to_string())?;
    stream.flush().await.map_err(|e| e.to_string())
}

/// Plain-text error response (`git` prints non-200 bodies directly to stderr).
pub async fn write_text_error(stream: &mut TcpStream, status: u16, message: &str) {
    let mut body = message.to_string();
    if !body.ends_with('\n') {
        body.push('\n');
    }
    let _ = write_response(stream, status, "text/plain; charset=utf-8", &[], body.as_bytes()).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn reads_chunked_post_with_expect_continue() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let req = read_request(&mut s).await.unwrap();
            write_response(&mut s, 200, "text/plain", &[], b"ok").await.unwrap();
            req
        });
        let mut client = TcpStream::connect(addr).await.unwrap();
        client
            .write_all(
                b"POST /p/abc/o/r.git/git-receive-pack HTTP/1.1\r\nHost: 127.0.0.1\r\nExpect: 100-continue\r\nTransfer-Encoding: chunked\r\n\r\n",
            )
            .await
            .unwrap();
        let mut cont = [0u8; 25];
        client.read_exact(&mut cont).await.unwrap();
        assert_eq!(&cont, b"HTTP/1.1 100 Continue\r\n\r\n");
        client.write_all(b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n").await.unwrap();
        let mut resp = Vec::new();
        client.read_to_end(&mut resp).await.unwrap();
        assert!(String::from_utf8_lossy(&resp).ends_with("ok"));
        let req = server.await.unwrap();
        assert_eq!(req.method, "POST");
        assert_eq!(req.body, b"hello world");
    }
}
