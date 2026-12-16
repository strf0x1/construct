//! Bounded, read-only file loading for the viewer. A file is read at most
//! `MAX_BYTES` and shown as at most `MAX_LINES`; binary and non-UTF-8 files
//! are refused with a clear message instead of flooding the terminal.

use std::io::Read;
use std::path::Path;

pub(crate) const MAX_BYTES: usize = 256 * 1024;
pub(crate) const MAX_LINES: usize = 4000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Content {
    Text { text: String, truncated: bool, bytes: u64 },
    Binary { bytes: u64, reason: &'static str },
    Unreadable(String),
}

impl Content {
    pub(crate) fn note(&self) -> Option<String> {
        match self {
            Self::Text { truncated: true, bytes, .. } => {
                let lines = if *bytes as usize > MAX_BYTES {
                    format!("first {}", size(MAX_BYTES as u64))
                } else {
                    format!("first {MAX_LINES} lines")
                };
                Some(format!(" ⚠ truncated · showing {lines} of {}", size(*bytes)))
            }
            _ => None,
        }
    }
}

pub(crate) fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut n = bytes as f64;
    let mut i = 0;
    while n >= 1024.0 && i + 1 < UNITS.len() {
        n /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{bytes} B") } else { format!("{n:.1} {}", UNITS[i]) }
}

pub(crate) fn read(path: &Path) -> Content {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => return Content::Unreadable(format!("cannot read {}: {e}", path.display())),
    };
    if meta.is_dir() {
        return Content::Unreadable(format!("{} is a directory", path.display()));
    }
    let total = meta.len();
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) => return Content::Unreadable(format!("cannot open {}: {e}", path.display())),
    };
    let mut bytes = Vec::new();
    if let Err(e) = file.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes) {
        return Content::Unreadable(format!("cannot read {}: {e}", path.display()));
    }
    let hit_bytes = bytes.len() > MAX_BYTES;
    if hit_bytes {
        bytes.truncate(MAX_BYTES);
    }
    if bytes.iter().take(8192).any(|&b| b == 0) {
        return Content::Binary { bytes: total.max(bytes.len() as u64), reason: "binary file" };
    }
    let (mut text, mut cut_char) = match std::str::from_utf8(&bytes) {
        Ok(s) => (s.to_string(), false),
        Err(e) if hit_bytes && e.error_len().is_none() && e.valid_up_to() > 0 => {
            let valid = e.valid_up_to();
            let s = String::from_utf8_lossy(&bytes[..valid]).into_owned();
            (s, true)
        }
        Err(_) => {
            return Content::Binary { bytes: total.max(bytes.len() as u64), reason: "not valid UTF-8" };
        }
    };
    let mut truncated = hit_bytes || cut_char;
    let _ = &mut cut_char;
    if text.lines().count() > MAX_LINES {
        let keep: String = text.lines().take(MAX_LINES).collect::<Vec<_>>().join("\n");
        text = keep;
        truncated = true;
    }
    Content::Text { text, truncated, bytes: total.max(bytes.len() as u64) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("construct-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    #[test]
    fn reads_text_and_refuses_binary_and_missing() {
        let p = temp("text");
        std::fs::write(&p, "hello\nworld\n").unwrap();
        assert_eq!(read(&p), Content::Text { text: "hello\nworld\n".into(), truncated: false, bytes: 12 });
        std::fs::write(&p, b"ab\0cd").unwrap();
        assert!(matches!(read(&p), Content::Binary { reason: "binary file", .. }));
        std::fs::write(&p, [0xff, 0xfe, 0xfd]).unwrap();
        assert!(matches!(read(&p), Content::Binary { reason: "not valid UTF-8", .. }));
        let _ = std::fs::remove_file(&p);
        assert!(matches!(read(&p), Content::Unreadable(_)));
    }

    #[test]
    fn large_files_are_bounded_with_a_truncated_notice() {
        let p = temp("large");
        let line = "0123456789abcdef\n";
        let big = line.repeat((MAX_BYTES / line.len()) + 100);
        std::fs::write(&p, &big).unwrap();
        let c = read(&p);
        match c {
            Content::Text { text, truncated, bytes } => {
                assert!(truncated);
                assert!(text.len() <= MAX_BYTES);
                assert!(bytes > MAX_BYTES as u64);
            }
            other => panic!("{other:?}"),
        }
        let lines: String = (0..MAX_LINES + 10).map(|i| format!("{i}\n")).collect();
        std::fs::write(&p, lines).unwrap();
        assert!(matches!(read(&p), Content::Text { truncated: true, .. }));
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn sizes_are_readable() {
        assert_eq!(size(12), "12 B");
        assert_eq!(size(2048), "2.0 KiB");
    }
}
