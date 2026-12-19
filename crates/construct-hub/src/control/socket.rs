//! The hub control socket's Unix socket transport (#360): sending one
//! request, binding the `0600` socket, and serving request lines until the
//! task is dropped. The protocol types live in the parent module.

use super::{MAX_LINE, Reply, Request, Response};
use anyhow::{Context, Result};
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::path::Path;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

/// Send one request to the hub at `socket`. `Ok(None)` means no hub is
/// listening there (no socket, or a stale one nobody accepts on); a path
/// that exists but is not a socket at all is an error, so a broken control
/// socket reads distinct from a stopped hub (#529).
pub async fn request(socket: &Path, req: &Request) -> Result<Option<Response>> {
    let stream = match UnixStream::connect(socket).await {
        Ok(s) => s,
        Err(e)
            if e.kind() == std::io::ErrorKind::NotFound
                || (e.kind() == std::io::ErrorKind::ConnectionRefused && path_is_socket(socket)) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(e).with_context(|| format!("connect {}", socket.display())),
    };
    let (read, mut write) = stream.into_split();
    let mut line = serde_json::to_vec(req)?;
    line.push(b'\n');
    write.write_all(&line).await?;
    let mut reply = String::new();
    BufReader::new(read.take(MAX_LINE * 16)).read_line(&mut reply).await?;
    if reply.is_empty() {
        anyhow::bail!("the hub closed the control socket without answering");
    }
    Ok(Some(serde_json::from_str(&reply).context("parse hub response")?))
}

/// Whether `path` exists and is a unix socket, live or stale.
fn path_is_socket(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket())
}

/// Bind the control socket at `path`, replacing a stale socket file (the
/// caller holds the instance lock, so no live hub owns it).
pub fn bind(path: &Path) -> Result<UnixListener> {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e).with_context(|| format!("remove stale {}", path.display())),
    }
    let listener = UnixListener::bind(path).with_context(|| format!("bind {}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .with_context(|| format!("chmod 600 {}", path.display()))?;
    Ok(listener)
}

/// Answer requests on `listener` with `handle` until the task is dropped.
pub async fn serve<H>(listener: UnixListener, handle: H)
where
    H: Fn(Request) -> Reply + Clone + Send + Sync + 'static,
{
    loop {
        let Ok((stream, _)) = listener.accept().await else { continue };
        let handle = handle.clone();
        tokio::spawn(async move {
            let (read, mut write) = stream.into_split();
            // What one connection may send in all, so a client cannot stream forever.
            let mut lines = BufReader::new(read.take(64 << 20));
            let mut line = String::new();
            loop {
                line.clear();
                match lines.read_line(&mut line).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) if n as u64 > MAX_LINE => return,
                    Ok(_) => {}
                }
                let reply = match serde_json::from_str::<Request>(line.trim()) {
                    Ok(req) => handle(req),
                    Err(e) => Response::error(format!("bad request: {e}")).into(),
                };
                let resp = match reply {
                    Reply::Now(r) => r,
                    Reply::Later(f) => f.await,
                };
                let Ok(mut out) = serde_json::to_vec(&resp) else { return };
                out.push(b'\n');
                if write.write_all(&out).await.is_err() {
                    return;
                }
            }
        });
    }
}
