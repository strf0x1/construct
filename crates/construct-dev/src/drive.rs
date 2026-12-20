//! Drive a TUI in a real pseudo-terminal and observe its screen.
//!
//! Script lines (one per line, # comments):
//!   wait <text> [timeout_ms]   block until <text> is on screen (fails on timeout)
//!   gone <text> [timeout_ms]   block until <text> is no longer on screen
//!   type/paste <text>          literal text / bracketed paste (paste: \n becomes a newline)
//!   key <name>                 enter esc tab backspace up down left right pgup pgdn
//!   click <text>               left click the first match on screen
//!   sleep <ms>
//!   snap [--style] [label]     print the screen with optional marked-up styles
//!   expect <text>              fail unless <text> is on screen now
//!   expect-style <text> <attrs>  fail unless every glyph of <text> has <attrs>:
//!                              fg=#rrggbb|0-255|default bg=… bold dim italic
//!                              underline inverse, ! to negate (`!bold`)
//!   image <path>               write the screen as SVG, or PNG if path ends .png
//!   resize <cols> <rows>
//!   settle <quiet_ms> [timeout_ms]  wait until the screen is quiet for quiet_ms;
//!                              records when it last changed ("settled")
//!
//! The `wait`, `gone` and `settle` timeouts, defaults included, double under
//! `CONSTRUCT_E2E_SLOW=1` (`limits::slow`); `sleep` and settle's quiet are literal.
//! Timings (first output, first non-blank frame, each wait) are reported so
//! the same driver measures load latency in the bench.

mod args;
mod frame;
mod keys;
mod queries;
mod timing;

use anyhow::{Context, Result, anyhow, bail};
use portable_pty::{CommandBuilder, NativePtySystem, PtySize, PtySystem};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::{limits::slow, style};
use args::{text_and_rest, text_and_timeout, unquote};

pub struct Driver {
    parser: vt100::Parser,
    rx: mpsc::Receiver<Vec<u8>>,
    writer: Box<dyn Write + Send>,
    master: Box<dyn portable_pty::MasterPty + Send>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    timings: timing::Timings,
    pub bytes: usize,
    carry: Vec<u8>,
    /// Synchronized updates held until they end, so a frame is read whole.
    frames: frame::Frames,
    closed: bool,
    /// Every byte the child wrote, escape sequences included.
    pub raw: Vec<u8>,
}

impl Driver {
    pub fn spawn(cmd: &[String], env: &[(String, String)], cwd: Option<&str>, cols: u16, rows: u16) -> Result<Self> {
        let pty = NativePtySystem::default();
        let pair = pty.openpty(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })?;
        // A relative program path means relative to us, not to `cwd`.
        let prog = match std::path::Path::new(&cmd[0]) {
            p if p.is_relative() && p.components().count() > 1 => std::env::current_dir()?.join(p),
            p => p.to_path_buf(),
        };
        let mut b = CommandBuilder::new(prog);
        b.args(&cmd[1..]);
        b.env("TERM", "xterm-256color");
        b.env("COLORTERM", "truecolor");
        // Agent shells export NO_COLOR, which hides colors; `--env NO_COLOR=1` puts it back.
        b.env_remove("NO_COLOR");
        b.env("TERM_PROGRAM", "construct-drive"); // not the developer's: no pictures unless asked
        // An empty value unsets the variable, so callers can keep the parent's
        // settings (CONSTRUCT_MODEL, …) from leaking into the child.
        for (k, v) in env {
            if v.is_empty() {
                b.env_remove(k);
            } else {
                b.env(k, v);
            }
        }
        if let Some(d) = cwd {
            b.cwd(d);
        } else if let Ok(d) = std::env::current_dir() {
            b.cwd(d);
        }
        let start = Instant::now();
        let child = pair.slave.spawn_command(b).context("spawning under pty")?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let (tx, rx) = mpsc::channel();
        let raw_log = std::env::var_os("DRIVE_RAW_LOG").and_then(|p| std::fs::File::create(p).ok());
        std::thread::spawn(move || {
            let mut raw_log = raw_log;
            let mut buf = [0u8; 65536];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if let Some(f) = raw_log.as_mut() {
                            let _ = f.write_all(&buf[..n]);
                        }
                        if tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Ok(Self {
            parser: vt100::Parser::new(nz(rows), nz(cols), 0),
            rx,
            writer,
            master: pair.master,
            child,
            timings: timing::Timings::new(start),
            bytes: 0,
            carry: Vec::new(),
            frames: frame::Frames::default(),
            closed: false,
            raw: Vec::new(),
        })
    }

    /// Feed pending output into the screen, a synchronized update only once
    /// it ends (`frame`). Returns false once the pty closed. Blocks up to
    /// `wait` for the first chunk, then drains whatever else is queued.
    pub fn pump(&mut self, wait: Duration) -> bool {
        let open = match self.rx.recv_timeout(wait) {
            Ok(b) => {
                self.ingest(&b);
                while let Ok(b) = self.rx.try_recv() {
                    self.ingest(&b);
                }
                true
            }
            Err(mpsc::RecvTimeoutError::Timeout) => true,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.closed = true;
                false
            }
        };
        let late = self.frames.expire(Instant::now(), !open);
        self.show(&late);
        open
    }

    /// Queries are answered as they arrive: a program waits on the reply.
    fn ingest(&mut self, b: &[u8]) {
        self.bytes += b.len();
        self.raw.extend_from_slice(b);
        let whole = self.frames.push(b, Instant::now());
        self.show(&whole);
        self.answer_queries(b);
    }

    fn show(&mut self, b: &[u8]) {
        if b.is_empty() {
            return;
        }
        self.parser.process(b);
        let parser = &self.parser;
        self.timings.output(|| !parser.screen().contents().trim().is_empty());
    }

    fn answer_queries(&mut self, chunk: &[u8]) {
        for r in queries::replies(&mut self.carry, chunk, self.parser.screen()) {
            let _ = self.writer.write_all(&r);
        }
        let _ = self.writer.flush();
    }

    pub fn text(&self) -> String {
        self.parser.screen().contents()
    }

    pub fn wait_for(&mut self, needle: &str, timeout: Duration, present: bool) -> Result<Duration> {
        let deadline = Instant::now() + timeout;
        loop {
            if self.text().contains(needle) == present {
                return Ok(self.timings.elapsed());
            }
            if Instant::now() >= deadline {
                bail!(
                    "timed out waiting for {}{needle:?}\n--- screen ---\n{}",
                    if present { "" } else { "absence of " },
                    self.text()
                );
            }
            if !self.pump(Duration::from_millis(5)) && self.text().contains(needle) != present {
                bail!("program exited while waiting for {needle:?}\n--- screen ---\n{}", self.text());
            }
        }
    }

    pub fn send(&mut self, bytes: &[u8]) -> Result<()> {
        self.writer.write_all(bytes)?;
        self.writer.flush()?;
        Ok(())
    }

    pub fn key(&mut self, name: &str) -> Result<()> {
        self.send(&keys::bytes(name)?)
    }

    pub fn resize(&mut self, cols: u16, rows: u16) -> Result<()> {
        self.master.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })?;
        self.parser.screen_mut().set_size(nz(rows), nz(cols));
        Ok(())
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.process_id()
    }

    pub fn kill(&mut self) {
        let _ = self.child.kill();
    }

    pub fn exited(&mut self) -> bool {
        self.closed || matches!(self.child.try_wait(), Ok(Some(_)))
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

pub fn run_script(d: &mut Driver, script: &str, out: &mut dyn Write) -> Result<Value> {
    let mut waits = vec![];
    for (n, raw) in script.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
        let res: Result<()> = (|| {
            match cmd {
                "wait" | "gone" => {
                    let (text, t) = text_and_timeout(rest);
                    let at = d.wait_for(&text, Duration::from_millis(slow(t.unwrap_or(10_000))), cmd == "wait")?;
                    waits.push(json!({ "line": n + 1, "text": text, "ms": at.as_secs_f64() * 1000.0, "kind": cmd }));
                }
                "type" | "paste" => d.send(&keys::input(cmd, rest))?,
                "click" => d.send(&keys::click(d.parser.screen(), &unquote(rest))?)?,
                "key" => {
                    d.key(rest.trim())?;
                    d.pump(Duration::from_millis(1));
                }
                "sleep" => {
                    let ms: u64 = rest.trim().parse().map_err(|_| anyhow!("sleep needs ms"))?;
                    let end = Instant::now() + Duration::from_millis(ms);
                    while Instant::now() < end {
                        d.pump(end.saturating_duration_since(Instant::now()).min(Duration::from_millis(20)));
                    }
                }
                "snap" => {
                    d.pump(Duration::from_millis(30));
                    let (styled, label) = match rest.trim().strip_prefix("--style") {
                        Some(l) => (true, l),
                        None => (false, rest),
                    };
                    let text = if styled { style::styled_text(d.parser.screen()) } else { d.text() };
                    writeln!(
                        out,
                        "--- snap {} @{:.0}ms ---",
                        unquote(label),
                        d.timings.elapsed().as_secs_f64() * 1000.0
                    )?;
                    for l in text.lines() {
                        writeln!(out, "{}", l.trim_end())?;
                    }
                    writeln!(out, "---")?;
                }
                "expect-style" => {
                    d.pump(Duration::from_millis(30));
                    let (text, spec) = text_and_rest(rest);
                    style::check(d.parser.screen(), &text, &style::Want::parse(&spec)?)
                        .map_err(|e| anyhow!("{e}\n--- screen ---\n{}", style::styled_text(d.parser.screen())))?;
                }
                "image" => {
                    d.pump(Duration::from_millis(30));
                    let path = std::path::PathBuf::from(unquote(rest));
                    style::write_image(d.parser.screen(), &path)?;
                    writeln!(out, "--- image {} ---", path.display())?;
                }
                "expect" => {
                    d.pump(Duration::from_millis(30));
                    let t = unquote(rest);
                    if !d.text().contains(&t) {
                        bail!("expected {t:?} on screen\n--- screen ---\n{}", d.text());
                    }
                }
                "settle" => {
                    let mut it = rest.split_whitespace();
                    let quiet: u64 = it.next().and_then(|x| x.parse().ok()).unwrap_or(500);
                    let timeout: u64 = slow(it.next().and_then(|x| x.parse().ok()).unwrap_or(30_000));
                    let deadline = Instant::now() + Duration::from_millis(timeout);
                    loop {
                        d.pump(Duration::from_millis(10));
                        if let Some(last) = d.timings.settled(Duration::from_millis(quiet)) {
                            waits.push(json!({ "line": n + 1, "kind": "settle", "ms": last.as_secs_f64() * 1000.0 }));
                            break;
                        }
                        if Instant::now() >= deadline {
                            bail!("screen never settled\n--- screen ---\n{}", d.text());
                        }
                    }
                }
                "resize" => {
                    let mut it = rest.split_whitespace();
                    let c = it.next().and_then(|x| x.parse().ok()).ok_or(anyhow!("resize cols rows"))?;
                    let r = it.next().and_then(|x| x.parse().ok()).ok_or(anyhow!("resize cols rows"))?;
                    d.resize(c, r)?;
                }
                other => bail!("unknown command {other}"),
            }
            Ok(())
        })();
        res.with_context(|| format!("script line {}: {raw}", n + 1))?;
    }
    Ok(d.timings.metrics(d.bytes, waits))
}

fn nz(n: u16) -> std::num::NonZeroU16 {
    std::num::NonZeroU16::new(n).unwrap_or(std::num::NonZeroU16::MIN)
}
