//! Terminal ownership for the full-screen TUI: enter raw mode and the
//! alternate screen, restore it on exit and around a terminal editor, and
//! keep library stderr off the screen while the TUI owns the terminal.

use anyhow::Result;
use construct_core::config::Paths;
use crossterm::event::{
    DisableBracketedPaste, EnableBracketedPaste, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use std::io::Write;

pub(super) struct Guard {
    pub(super) kbd: bool,
}

impl Drop for Guard {
    fn drop(&mut self) {
        restore(self.kbd);
    }
}

/// Alternate-scroll mode: in the alternate screen the terminal turns the wheel
/// into up/down keys, so scrolling works without mouse capture and the
/// terminal keeps native selection. Reset on every exit path.
const ALT_SCROLL_ON: &str = "\x1b[?1007h";
const ALT_SCROLL_OFF: &str = "\x1b[?1007l";

pub(super) fn restore(kbd: bool) {
    let mut out = std::io::stdout();
    if kbd {
        let _ = execute!(out, PopKeyboardEnhancementFlags);
    }
    let _ = out.write_all(crate::app::MOUSE_OFF);
    let _ = out.write_all(ALT_SCROLL_OFF.as_bytes());
    let _ = execute!(out, DisableBracketedPaste, LeaveAlternateScreen, crossterm::cursor::Show);
    let _ = terminal::disable_raw_mode();
}

pub(super) fn enter_terminal() -> Result<()> {
    terminal::enable_raw_mode()?;
    let mut out = std::io::stdout();
    execute!(out, EnterAlternateScreen, EnableBracketedPaste)?;
    out.write_all(ALT_SCROLL_ON.as_bytes())?;
    out.flush()?;
    // Push unconditionally: asking the terminal first costs up to 2s on
    // terminals that never answer, and the flags are ignored where unsupported.
    let _ = execute!(out, PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES));
    Ok(())
}

/// Point fd 2 at a log file while the TUI owns the terminal, so a library
/// writing to stderr can't scribble over the screen. Returns the saved fd.
pub(super) fn quiet_stderr(paths: &Paths) -> Option<i32> {
    use std::os::fd::AsRawFd;
    let _ = std::fs::create_dir_all(&paths.home);
    let f = std::fs::OpenOptions::new().create(true).append(true).open(paths.home.join("stderr.log")).ok()?;
    // SAFETY: dup/dup2 on valid descriptors; the file outlives the call via dup2.
    unsafe {
        let saved = libc::dup(2);
        if saved < 0 || libc::dup2(f.as_raw_fd(), 2) < 0 {
            return None;
        }
        Some(saved)
    }
}

pub(super) fn restore_stderr(saved: Option<i32>) {
    if let Some(fd) = saved {
        // SAFETY: restoring the descriptor saved by quiet_stderr.
        unsafe {
            libc::dup2(fd, 2);
            libc::close(fd);
        }
    }
}
