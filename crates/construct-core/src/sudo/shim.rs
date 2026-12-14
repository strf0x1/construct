//! Sandbox-side `sudo` / `sudoedit` shim: invoked when `argv[0]` ends in
//! `sudo` or `sudoedit` and `CONSTRUCT_SUDO_BROKER` points at the host
//! broker's Unix socket (#519, ADR 0090).
//!
//! The design choice: runs synchronously before tokio starts, captures `cwd`
//! and bounded piped `stdin` inside the sandbox, forwards `(program, argv,
//! cwd, stdin)` over the per-call Unix socket, and exits with the broker's
//! exit code. Passwords never cross into the sandbox.

use super::protocol::{self, MAX_INPUT_BYTES, Request, Response};
use std::io::{IsTerminal, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;

/// True when this process was started as the sandboxed `sudo` or `sudoedit` shim.
pub fn is_invoked(argv0: &str) -> bool {
    let base = Path::new(argv0).file_name().and_then(|s| s.to_str());
    matches!(base, Some("sudo" | "sudoedit")) && std::env::var_os(super::BROKER_ENV).is_some()
}

/// Execute the `sudo` shim and exit with the broker's exit status.
pub fn run(argv0: &str, args: &[String]) -> ! {
    match run_inner(argv0, args) {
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

fn run_inner(argv0: &str, args: &[String]) -> Result<Response, String> {
    let sock = std::env::var(super::BROKER_ENV)
        .map_err(|_| "construct sudo shim: broker socket env var is missing".to_string())?;
    let program = Path::new(argv0).file_name().and_then(|s| s.to_str()).unwrap_or("sudo").to_string();
    let cwd = std::env::current_dir()
        .map(|p| p.display().to_string())
        .map_err(|e| format!("construct sudo shim: cannot determine cwd: {e}"))?;

    let mut stdin = Vec::new();
    if !std::io::stdin().is_terminal() {
        let mut limited = std::io::stdin().take((MAX_INPUT_BYTES + 1) as u64);
        limited.read_to_end(&mut stdin).map_err(|e| format!("sudo: reading stdin: {e}"))?;
        if stdin.len() > MAX_INPUT_BYTES {
            return Err(format!("sudo: stdin exceeds {MAX_INPUT_BYTES} byte broker limit"));
        }
    }

    let req = Request { program, argv: args.to_vec(), cwd, stdin };
    let mut stream =
        UnixStream::connect(&sock).map_err(|e| format!("construct sudo shim: cannot reach host broker: {e}"))?;
    protocol::write_sync(&mut stream, &req)?;
    protocol::read_sync(&mut stream)
}
