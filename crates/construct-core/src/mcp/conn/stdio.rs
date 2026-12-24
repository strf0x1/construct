//! One running MCP server over stdio: spawn it under the sandbox, read
//! newline-delimited JSON-RPC from stdout, and shut it down cleanly on EOF.
//!
//! The design choice a reader must know: one reader task owns the server's
//! stdout. It delivers responses, answers the server's own requests (`ping`
//! with `{}`, anything else with "method not found"), marks `tools_dirty` on
//! `notifications/tools/list_changed`, and when stdout ends marks the
//! connection dead and fails every pending request at once.

use super::request::write;
use super::roots;
use super::{Root, START_TIMEOUT, State};
use crate::config::McpServer;
use crate::sandbox::Policy;
use anyhow::{Result, anyhow, bail};
use serde_json::Value;
use std::collections::VecDeque;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::{Child, ChildStdin};
use tokio::sync::Mutex;

/// The tail of the server's stderr kept for a startup error.
const STDERR_TAIL: usize = 4096;
/// After stdin closes, how long a server gets to exit before SIGTERM.
const GRACE: Duration = Duration::from_secs(2);

pub(super) type Stdin = Arc<Mutex<ChildStdin>>;

pub(super) struct StdioConn {
    pub(super) stdin: Stdin,
    pub(super) state: Arc<State>,
    pub(super) next: AtomicU64,
    child: Option<Child>,
    stderr: Arc<std::sync::Mutex<VecDeque<u8>>>,
    stderr_done: Option<tokio::task::JoinHandle<()>>,
}

impl StdioConn {
    pub(super) fn alive(&self) -> bool {
        !self.state.lock().dead
    }

    /// `e` with the tail of the server's stderr, once the server has exited
    /// or half a second has passed.
    pub(super) async fn with_stderr(&mut self, e: anyhow::Error) -> anyhow::Error {
        if let Some(h) = self.stderr_done.take() {
            let _ = tokio::time::timeout(Duration::from_millis(500), h).await;
        }
        let tail = self.stderr.lock().map(|mut b| String::from_utf8_lossy(b.make_contiguous()).into_owned());
        match tail {
            Ok(t) if !t.trim().is_empty() => anyhow!("{e:#}\nserver stderr:\n{}", t.trim_end()),
            _ => e,
        }
    }

    /// Release stdin so the server drains what is buffered, reads EOF and
    /// exits, then wait for the process.
    pub(super) async fn shutdown(mut self) {
        let Some(mut child) = self.child.take() else { return };
        drop(self);
        if tokio::time::timeout(GRACE, child.wait()).await.is_err() {
            if let Some(pid) = child.id() {
                // SAFETY: a plain kill(2) on our own unreaped child.
                unsafe { libc::kill(pid as i32, libc::SIGTERM) };
            }
            let _ = child.wait().await;
        }
    }
}

impl Drop for StdioConn {
    /// The spec's order: close stdin, give the server a moment to exit, then
    /// SIGTERM so the sandbox helper can sweep the server's whole tree.
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else { return };
        let term = |c: &Child| {
            if let Some(pid) = c.id() {
                // SAFETY: a plain kill(2) on our own unreaped child.
                unsafe { libc::kill(pid as i32, libc::SIGTERM) };
            }
        };
        match tokio::runtime::Handle::try_current() {
            Ok(h) => {
                h.spawn(async move {
                    if tokio::time::timeout(GRACE, child.wait()).await.is_err() {
                        term(&child);
                        let _ = child.wait().await;
                    }
                });
            }
            Err(_) => term(&child),
        }
    }
}

pub(super) async fn start(
    cfg: &McpServer,
    policy: &Policy,
    tools_dirty: Arc<AtomicBool>,
    roots: Arc<Vec<Root>>,
) -> Result<StdioConn> {
    let mut cmd = policy.spawn(&cfg.command, &cfg.args);
    cmd.envs(&cfg.env).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // A named secret that isn't set is left out: many keys are optional
    // (Context7 works without one, with lower rate limits).
    for name in &cfg.secrets {
        if let Some(v) = crate::secrets::optional(name) {
            cmd.env(name, v);
        }
    }
    let mut child =
        cmd.spawn().map_err(|e| crate::sandbox::binary_gone(&e).map_or_else(|| anyhow!(e), |why| anyhow!(why)))?;
    let (Some(stdin), Some(stdout), Some(mut stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        bail!("no stdio pipes");
    };
    let stdin: Stdin = Arc::new(Mutex::new(stdin));
    let state = Arc::new(State::default());
    tokio::spawn(read(stdout, Arc::downgrade(&stdin), state.clone(), tools_dirty, roots));
    // Drained continuously, or a chatty server would block on a full pipe.
    let tail = Arc::new(std::sync::Mutex::new(VecDeque::with_capacity(STDERR_TAIL)));
    let t = tail.clone();
    let stderr_done = tokio::spawn(async move {
        let mut buf = [0u8; 1024];
        while let Ok(n) = stderr.read(&mut buf).await
            && n > 0
        {
            if let Ok(mut q) = t.lock() {
                q.extend(&buf[..n]);
                let over = q.len().saturating_sub(STDERR_TAIL);
                q.drain(..over);
            }
        }
    });
    Ok(StdioConn {
        stdin,
        state,
        next: AtomicU64::new(1),
        child: Some(child),
        stderr: tail,
        stderr_done: Some(stderr_done),
    })
}

/// The reader task. Lines are read as bytes, so one that isn't UTF-8 (or
/// isn't JSON) is skipped rather than ending the connection.
async fn read(
    stdout: tokio::process::ChildStdout,
    stdin: Weak<Mutex<ChildStdin>>,
    state: Arc<State>,
    tools_dirty: Arc<AtomicBool>,
    roots: Arc<Vec<Root>>,
) {
    let mut r = BufReader::new(stdout);
    let mut line = Vec::new();
    loop {
        line.clear();
        match r.read_until(b'\n', &mut line).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let Ok(v) = serde_json::from_slice::<Value>(&line) else { continue };
        match (v.get("method").and_then(Value::as_str), v.get("id")) {
            (Some(method), Some(id)) => {
                let reply = roots::server_reply(method, id, &roots);
                if let Some(stdin) = stdin.upgrade() {
                    let _ = write(&stdin, &state, &reply, START_TIMEOUT).await;
                }
            }
            (Some("notifications/progress"), None) => {
                if let Some(id) = v["params"]["progressToken"].as_u64() {
                    state.progress(id);
                }
            }
            (Some("notifications/tools/list_changed"), None) => {
                tools_dirty.store(true, Ordering::Release);
            }
            (Some(_), None) => {}
            (None, Some(id)) => {
                if let Some(w) = id.as_u64().and_then(|id| state.take(id)) {
                    let _ = w.tx.send(v);
                }
            }
            (None, None) => {}
        }
    }
    state.close();
}
