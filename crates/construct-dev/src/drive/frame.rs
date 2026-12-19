//! Whole frames for the screen a drive script reads. A TUI draws each frame
//! inside a synchronized update (`ESC[?2026h` … `ESC[?2026l`) so a terminal
//! shows it at once; the pty hands it over in pieces of whatever size the
//! kernel chose. Applied as they arrive, a `wait` could match the first rows
//! of a frame and the `expect` after it read a screen whose last rows weren't
//! drawn yet: a flake that only a slow runner hits. So the bytes of an update
//! are held until it ends, as a terminal does.
//!
//! The design choice: an update that never ends is let through after
//! `STALE`, as terminals time it out, so a crashed or misbehaving program is
//! still seen rather than frozen on its last whole frame.

use std::time::{Duration, Instant};

const BEGIN: &[u8] = b"\x1b[?2026h";
const END: &[u8] = b"\x1b[?2026l";

/// How long an update may stay open before what it holds is shown anyway.
const STALE: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct Frames {
    /// Bytes of the update still open, from its `BEGIN`.
    held: Vec<u8>,
    /// When the open update began; `None` outside one.
    open: Option<Instant>,
    /// The end of the last chunk, when it could be the start of a marker.
    tail: Vec<u8>,
}

impl Frames {
    /// Take `chunk` as it came from the pty at `now`; the bytes the screen
    /// may show now, in order.
    pub(super) fn push(&mut self, chunk: &[u8], now: Instant) -> Vec<u8> {
        let mut data = std::mem::take(&mut self.tail);
        data.extend_from_slice(chunk);
        let mut out = Vec::new();
        let mut rest = data.as_slice();
        loop {
            let marker = if self.open.is_some() { END } else { BEGIN };
            match find(rest, marker) {
                Some(at) => {
                    let (before, after) = rest.split_at(at + marker.len());
                    if self.open.take().is_some() {
                        self.held.extend_from_slice(before);
                        out.append(&mut self.held);
                    } else {
                        out.extend_from_slice(&rest[..at]);
                        self.held.extend_from_slice(marker);
                        self.open = Some(now);
                    }
                    rest = after;
                }
                None => {
                    // A marker split across chunks: keep its start for the next one.
                    let keep = partial(rest, marker);
                    let (now_part, later) = rest.split_at(rest.len() - keep);
                    if self.open.is_some() {
                        self.held.extend_from_slice(now_part);
                    } else {
                        out.extend_from_slice(now_part);
                    }
                    self.tail = later.to_vec();
                    return out;
                }
            }
        }
    }

    /// What an update open since before `now - STALE` holds, let through; or,
    /// with `all`, whatever is held (the pty closed). Empty otherwise.
    pub(super) fn expire(&mut self, now: Instant, all: bool) -> Vec<u8> {
        let stale = self.open.is_some_and(|t| now.duration_since(t) >= STALE);
        if !(stale || all) {
            return Vec::new();
        }
        self.open = None;
        let mut out = std::mem::take(&mut self.held);
        out.append(&mut self.tail);
        out
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// The length of the longest end of `data` that `marker` starts with.
fn partial(data: &[u8], marker: &[u8]) -> usize {
    (1..marker.len()).rev().find(|&n| data.len() >= n && data.ends_with(&marker[..n])).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(body: &str) -> Vec<u8> {
        [BEGIN, body.as_bytes(), END].concat()
    }

    #[test]
    fn an_update_is_shown_whole_however_the_pty_splits_it() {
        let stream = [b"hello ".as_slice(), &frame("row one\r\nrow two"), b" after"].concat();
        // Every split point, including inside a marker.
        for cut in 0..=stream.len() {
            let mut f = Frames::default();
            let t = Instant::now();
            let first = f.push(&stream[..cut], t);
            // Nothing of the frame shows until its end has arrived.
            let ended = find(&stream[..cut], END).is_some();
            let shown = String::from_utf8_lossy(&first);
            assert_eq!(shown.contains("row one"), ended, "cut {cut}: {shown:?}");
            let second = f.push(&stream[cut..], t);
            assert_eq!([first, second].concat(), stream, "cut {cut}: nothing lost or reordered");
        }
    }

    #[test]
    fn an_update_that_never_ends_is_shown_after_a_while_or_when_the_pty_closes() {
        let t = Instant::now();
        let mut f = Frames::default();
        assert_eq!(f.push(b"a\x1b[?2026hhalf", t), b"a");
        assert!(f.expire(t + Duration::from_millis(10), false).is_empty());
        assert_eq!(f.expire(t + STALE, false), b"\x1b[?2026hhalf");
        // After that, bytes go straight through until the next update.
        assert_eq!(f.push(b"more", t + STALE), b"more");
        let mut f = Frames::default();
        f.push(b"\x1b[?2026hcut short\x1b[?20", t);
        assert_eq!(f.expire(t, true), b"\x1b[?2026hcut short\x1b[?20");
    }
}
