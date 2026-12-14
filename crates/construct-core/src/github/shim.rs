//! Sandbox-side `gh` shim: invoked when `argv[0]` ends in `gh` and
//! `CONSTRUCT_GH_BROKER` points at the host broker's Unix socket (#496).
//!
//! The design choice: runs synchronously before tokio starts, reads any file
//! arguments (`--body-file`, `--input`, `-F k=@file`, `release upload`) inside
//! the sandbox so Landlock/Seatbelt enforces file access, gathers safe local
//! git hints (current branch / `--fill` commit), and forwards everything over
//! the broker socket.

use super::classify;
use super::protocol::{self, FilePayload, MAX_INPUT_BYTES, Request, Response};
use std::io::{IsTerminal, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;

/// True when this process was started as the sandboxed `gh` shim.
pub fn is_invoked(argv0: &str) -> bool {
    let base = Path::new(argv0).file_name().and_then(|s| s.to_str());
    base == Some("gh") && std::env::var_os(super::BROKER_ENV).is_some()
}

/// Execute the `gh` shim and exit with the broker's exit status.
pub fn run(args: &[String]) -> ! {
    match run_inner(args) {
        Ok(resp) => {
            let _ = std::io::stdout().write_all(&resp.stdout);
            let _ = std::io::stderr().write_all(&resp.stderr);
            std::process::exit(resp.exit)
        }
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(1)
        }
    }
}

fn run_inner(args: &[String]) -> Result<Response, String> {
    let sock = std::env::var(super::BROKER_ENV)
        .map_err(|_| "construct github shim: broker socket env var is missing".to_string())?;
    let gh_repo = std::env::var("GH_REPO").ok().filter(|s| !s.trim().is_empty());
    let parsed = classify::parse(args, gh_repo.as_deref());

    let mut total_bytes = 0usize;
    let mut files = Vec::new();
    for fa in &parsed.file_args {
        let meta = std::fs::metadata(&fa.path).map_err(|e| format!("gh: cannot read {}: {e}", fa.path))?;
        if meta.len() as usize > MAX_INPUT_BYTES || total_bytes + meta.len() as usize > MAX_INPUT_BYTES {
            return Err(format!("gh: file {} exceeds {MAX_INPUT_BYTES} byte broker limit", fa.path));
        }
        let bytes = std::fs::read(&fa.path).map_err(|e| format!("gh: cannot read {}: {e}", fa.path))?;
        total_bytes += bytes.len();
        let name = Path::new(&fa.path)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty() && !n.contains('/'))
            .unwrap_or("input")
            .to_string();
        files.push(FilePayload { arg_index: fa.arg_index, prefix: fa.prefix.clone(), name, bytes });
    }

    let mut stdin = Vec::new();
    if parsed.reads_stdin && !std::io::stdin().is_terminal() {
        let cap = MAX_INPUT_BYTES.saturating_sub(total_bytes);
        let mut limited = std::io::stdin().take((cap + 1) as u64);
        limited.read_to_end(&mut stdin).map_err(|e| format!("gh: reading stdin: {e}"))?;
        if stdin.len() > cap {
            return Err(format!("gh: stdin exceeds {MAX_INPUT_BYTES} byte broker limit"));
        }
    }

    let branch_hint = if parsed.needs_branch { local_git_branch() } else { None };
    let fill_hint = if parsed.has_fill { local_git_fill() } else { None };

    let req = Request { argv: args.to_vec(), gh_repo, branch_hint, fill_hint, files, stdin };
    let mut stream =
        UnixStream::connect(&sock).map_err(|e| format!("construct github shim: cannot reach host broker: {e}"))?;
    protocol::write_sync(&mut stream, &req)?;
    protocol::read_sync(&mut stream)
}

fn local_git_branch() -> Option<String> {
    let out = Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!name.is_empty() && name != "HEAD").then_some(name)
}

fn local_git_fill() -> Option<(String, String)> {
    let out =
        Command::new("git").args(["log", "-1", "--format=%s%x00%b"]).env("GIT_TERMINAL_PROMPT", "0").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (title, body) = text.split_once('\0')?;
    let title = title.trim().to_string();
    (!title.is_empty()).then_some((title, body.trim().to_string()))
}
