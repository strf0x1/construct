//! Length-prefixed JSON wire framing between the sandboxed `gh` shim and the
//! host-side credential broker over a per-call Unix socket (#496).
//!
//! The design choice: every message is a 4-byte big-endian length prefix plus
//! a bounded JSON payload, so both the synchronous shim (`std::os::unix::net`)
//! and the async host broker (`tokio::net`) share one tiny framing contract.

use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Upper bound on a single request or response frame (16 MiB).
pub const MAX_FRAME: usize = 16 * 1024 * 1024;
/// Upper bound on file + stdin bytes forwarded from the sandbox (4 MiB).
pub const MAX_INPUT_BYTES: usize = 4 * 1024 * 1024;

/// A sandbox-read file attached to a `gh` flag (`--body-file`, `--input`,
/// `-F key=@file`, or `release upload <tag> <file>`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FilePayload {
    /// Index in `argv` of the argument that carries this file path.
    pub arg_index: usize,
    /// Prefix before the path when the flag combines flag/key and path
    /// (e.g. `"--body-file="`, `"query=@"`, `""`).
    pub prefix: String,
    /// Safe filename hint (basename only) for the host scratch file.
    pub name: String,
    pub bytes: Vec<u8>,
}

/// One `gh` invocation sent from the sandbox shim to the host broker.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Request {
    /// Arguments passed to `gh` (excluding `argv[0]`).
    pub argv: Vec<String>,
    /// Value of `GH_REPO` inside the sandbox, if set.
    #[serde(default)]
    pub gh_repo: Option<String>,
    /// Current branch name queried inside the sandbox (`git rev-parse --abbrev-ref HEAD`).
    #[serde(default)]
    pub branch_hint: Option<String>,
    /// `(title, body)` from the latest commit when `--fill` is used.
    #[serde(default)]
    pub fill_hint: Option<(String, String)>,
    /// Bytes of local files named by file-reading flags, read under Landlock/Seatbelt.
    #[serde(default)]
    pub files: Vec<FilePayload>,
    /// Stdin bytes captured when stdin is piped to `gh`.
    #[serde(default)]
    pub stdin: Vec<u8>,
}

/// Host broker's reply returned to the sandbox shim.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Response {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit: i32,
}

impl Response {
    pub fn error(msg: impl Into<String>) -> Self {
        let mut s = msg.into();
        if !s.ends_with('\n') {
            s.push('\n');
        }
        Self { stdout: Vec::new(), stderr: s.into_bytes(), exit: 1 }
    }
}

/// Write one length-prefixed JSON frame synchronously (used by the shim).
pub fn write_sync<W: Write, T: Serialize>(w: &mut W, value: &T) -> Result<(), String> {
    let body = serde_json::to_vec(value).map_err(|e| format!("encode frame: {e}"))?;
    if body.len() > MAX_FRAME {
        return Err(format!("frame exceeds {MAX_FRAME} byte limit"));
    }
    let len = u32::try_from(body.len()).map_err(|_| "frame too large".to_string())?;
    w.write_all(&len.to_be_bytes())
        .and_then(|()| w.write_all(&body))
        .and_then(|()| w.flush())
        .map_err(|e| e.to_string())
}

/// Read one length-prefixed JSON frame synchronously (used by the shim).
pub fn read_sync<R: Read, T: for<'de> Deserialize<'de>>(r: &mut R) -> Result<T, String> {
    let mut hdr = [0u8; 4];
    r.read_exact(&mut hdr).map_err(|e| format!("read header: {e}"))?;
    let len = u32::from_be_bytes(hdr) as usize;
    if len > MAX_FRAME {
        return Err(format!("frame exceeds {MAX_FRAME} byte limit"));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).map_err(|e| format!("read body: {e}"))?;
    serde_json::from_slice(&buf).map_err(|e| format!("decode frame: {e}"))
}

/// Write one length-prefixed JSON frame asynchronously (used by the broker).
pub async fn write_async<W: AsyncWriteExt + Unpin, T: Serialize>(w: &mut W, value: &T) -> Result<(), String> {
    let body = serde_json::to_vec(value).map_err(|e| format!("encode frame: {e}"))?;
    if body.len() > MAX_FRAME {
        return Err(format!("frame exceeds {MAX_FRAME} byte limit"));
    }
    let len = u32::try_from(body.len()).map_err(|_| "frame too large".to_string())?;
    w.write_all(&len.to_be_bytes()).await.map_err(|e| e.to_string())?;
    w.write_all(&body).await.map_err(|e| e.to_string())?;
    w.flush().await.map_err(|e| e.to_string())
}

/// Read one length-prefixed JSON frame asynchronously (used by the broker).
pub async fn read_async<R: AsyncReadExt + Unpin, T: for<'de> Deserialize<'de>>(r: &mut R) -> Result<T, String> {
    let mut hdr = [0u8; 4];
    r.read_exact(&mut hdr).await.map_err(|e| format!("read header: {e}"))?;
    let len = u32::from_be_bytes(hdr) as usize;
    if len > MAX_FRAME {
        return Err(format!("frame exceeds {MAX_FRAME} byte limit"));
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await.map_err(|e| format!("read body: {e}"))?;
    serde_json::from_slice(&buf).map_err(|e| format!("decode frame: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_round_trip_preserves_request_and_response() {
        let req = Request {
            argv: vec!["issue".into(), "view".into(), "496".into()],
            gh_repo: Some("strf0x1/construct".into()),
            branch_hint: Some("main".into()),
            fill_hint: None,
            files: vec![],
            stdin: b"hello".to_vec(),
        };
        let mut wire = Vec::new();
        write_sync(&mut wire, &req).unwrap();
        let decoded: Request = read_sync(&mut wire.as_slice()).unwrap();
        assert_eq!(decoded, req);
    }
}
