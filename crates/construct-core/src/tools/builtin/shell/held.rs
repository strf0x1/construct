//! A running command's output, held in bounded memory: all of it up to a
//! limit, then its start and a rolling tail.
//!
//! The design choice: it counts every byte it lets go, so the result can say
//! that output is missing and how much, instead of passing for the whole.

const MAX: usize = 8 * 1024 * 1024;
const HEAD: usize = 64 * 1024;
const TAIL: usize = 4 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Held {
    buf: Vec<u8>,
    seen: usize,
    /// Bytes of the command's output no longer held.
    pub(super) dropped: usize,
}

impl Held {
    pub(super) fn push(&mut self, chunk: &[u8]) {
        self.seen += chunk.len();
        self.buf.extend_from_slice(chunk);
        if self.buf.len() > MAX {
            let tail = self.buf.split_off(self.buf.len() - TAIL);
            self.buf.truncate(HEAD);
            self.dropped = self.seen - HEAD - TAIL;
            let gap = format!("\n[… {} bytes of middle output dropped …]\n", self.dropped);
            self.buf.extend_from_slice(gap.as_bytes());
            self.buf.extend_from_slice(&tail);
        }
    }

    pub(super) fn text(&self) -> String {
        String::from_utf8_lossy(&self.buf).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_dropped_byte_is_counted_however_often_the_middle_goes() {
        for total in [MAX, MAX + 1, 12_000_000, 30_000_000] {
            let mut held = Held::default();
            let mut left = total;
            while left > 0 {
                let n = left.min(16_384);
                held.push(&vec![b'x'; n]);
                left -= n;
            }
            let kept = held.text().bytes().filter(|b| *b == b'x').count();
            assert_eq!(kept + held.dropped, total);
            assert_eq!(held.dropped > 0, total > MAX);
        }
    }
}
