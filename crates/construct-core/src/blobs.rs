//! The project's blob store: image bytes a tool result carries, named by
//! their SHA-256 under `$CONSTRUCT_HOME/projects/<id>/blobs/`, so the journal
//! keeps a 64-character reference instead of megabytes of base64 and a
//! resumed session sends the same pixels it saw.
//!
//! The one choice to know: bytes join a request only in [`Blobs::inline`],
//! after every size the harness measures (compaction, bytes per token, the
//! journal's `request` row) was taken from the placeholder body (ADR 0085).
//! Blobs are never deleted; content addressing makes a re-read free.

use crate::config::Paths;
use crate::llm::{ImageRef, Message, image::SCHEME};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Blobs {
    dir: PathBuf,
}

impl Blobs {
    /// The store of the project containing `cwd`.
    pub fn for_project(paths: &Paths, cwd: &Path) -> Self {
        Self::at(crate::project::dir_for(paths, cwd).join("blobs"))
    }

    pub fn at(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Keep `bytes`, returning their name. Writing the same bytes twice
    /// writes once; a reader never sees a half-written blob.
    pub fn put(&self, bytes: &[u8]) -> std::io::Result<String> {
        let name: String = Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
        let path = self.dir.join(&name);
        if path.exists() {
            return Ok(name);
        }
        std::fs::create_dir_all(&self.dir)?;
        let tmp = self.dir.join(format!(".{name}.{}", std::process::id()));
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, &path)?;
        Ok(name)
    }

    fn path(&self, name: &str) -> Option<PathBuf> {
        (name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit())).then(|| self.dir.join(name))
    }

    fn has(&self, r: &ImageRef) -> bool {
        self.path(&r.blob).is_some_and(|p| p.is_file())
    }

    /// The bytes of blob `name`, if this store holds them. A reader above the
    /// engine (the ACP server, showing a client the images a call returned)
    /// reads them here; the name is validated as a 64-char hex before the
    /// path is built, so a reference in a journal cannot escape the store.
    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.path(name)?).ok()
    }

    /// Delete the blobs no journal row references (`keep`) and that are at
    /// least `older_than_ms` old at `now_ms` — the sweep behind issue #490,
    /// "stored images are never deleted". The age rule is what makes it safe
    /// to run while another session writes: a picture whose bytes landed a
    /// moment ago still has its reference in flight, and a young blob is left
    /// alone until the next sweep. Returns how many files were removed; a
    /// store that does not exist yet is simply empty.
    pub fn reclaim(&self, keep: &HashSet<String>, older_than_ms: u64, now_ms: u64) -> std::io::Result<usize> {
        let entries = match std::fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(_) => return Ok(0),
        };
        let mut removed = 0;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_hex = name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit());
            if !is_hex || keep.contains(&name) {
                continue;
            }
            let Ok(modified) = entry.metadata().and_then(|m| m.modified()) else { continue };
            let Ok(landed) = modified.duration_since(std::time::UNIX_EPOCH) else { continue };
            if now_ms.saturating_sub(landed.as_millis() as u64) < older_than_ms {
                continue;
            }
            if std::fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// `msgs` without references to blobs this store lacks (a home copied
    /// without them), so the wire never names bytes it cannot send.
    pub fn present<'a>(&self, msgs: &'a [Message]) -> Cow<'a, [Message]> {
        if msgs.iter().flat_map(|m| &m.images).all(|r| self.has(r)) {
            return Cow::Borrowed(msgs);
        }
        let kept = msgs
            .iter()
            .map(|m| Message { images: m.images.iter().filter(|r| self.has(r)).cloned().collect(), ..m.clone() })
            .collect();
        Cow::Owned(kept)
    }

    /// `body` with each placeholder URL replaced by a `data:` URL of its
    /// blob. A placeholder whose blob cannot be read stays as it was.
    pub fn inline(&self, body: Vec<u8>) -> Vec<u8> {
        let marker = format!("\"{SCHEME}");
        let Some(first) = find(&body, marker.as_bytes(), 0) else { return body };
        let mut out = Vec::with_capacity(body.len());
        let mut at = 0;
        let mut next = Some(first);
        while let Some(start) = next {
            let url_start = start + 1;
            let Some(end) = find(&body, b"\"", url_start) else { break };
            out.extend_from_slice(&body[at..url_start]);
            let url = std::str::from_utf8(&body[url_start..end]).unwrap_or_default();
            match self.data_url(url) {
                Some(data) => out.extend_from_slice(data.as_bytes()),
                None => out.extend_from_slice(&body[url_start..end]),
            }
            at = end;
            next = find(&body, marker.as_bytes(), end);
        }
        out.extend_from_slice(&body[at..]);
        out
    }

    fn data_url(&self, url: &str) -> Option<String> {
        let (mime, name) = url.strip_prefix(SCHEME)?.split_once(';')?;
        let bytes = std::fs::read(self.path(name)?).ok()?;
        Some(format!("data:{mime};base64,{}", crate::base64::encode(&bytes)))
    }
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    hay.get(from..)?.windows(needle.len()).position(|w| w == needle).map(|i| i + from)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store in its own directory, removed when the test ends.
    struct Store(PathBuf, Blobs);

    impl Drop for Store {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn store(tag: &str) -> Store {
        let dir = std::env::temp_dir().join(format!("construct-blobs-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Store(dir.clone(), Blobs::at(dir))
    }

    fn image(blob: &str) -> ImageRef {
        ImageRef { blob: blob.into(), mime: "image/png".into(), name: "a.png".into(), width: None, height: None }
    }

    #[test]
    fn the_same_bytes_are_one_blob() {
        let Store(_, blobs) = &store("same");
        let a = blobs.put(b"png").unwrap();
        assert_eq!(a, blobs.put(b"png").unwrap());
        assert_eq!(a.len(), 64);
        assert!(blobs.has(&image(&a)));
        assert!(!blobs.has(&image("../../etc/passwd")), "a name is a hash or nothing");
    }

    #[test]
    fn placeholders_become_data_urls_and_the_rest_is_untouched() {
        let Store(_, blobs) = &store("inline");
        let name = blobs.put(b"foo").unwrap();
        let r = image(&name);
        let body = format!(r#"{{"a":"{0}","b":"x","c":"{0}","d":"{SCHEME}image/png;{1}"}}"#, r.url(), "0".repeat(64));
        let out = String::from_utf8(blobs.inline(body.into_bytes())).unwrap();
        assert_eq!(out.matches("data:image/png;base64,Zm9v").count(), 2, "{out}");
        assert!(out.contains(r#""b":"x""#));
        assert!(out.contains(&format!("{SCHEME}image/png;{}", "0".repeat(64))), "a missing blob stays named: {out}");
        assert_eq!(blobs.inline(b"{\"plain\":1}".to_vec()), b"{\"plain\":1}");
    }

    #[test]
    fn references_to_missing_blobs_are_dropped_before_the_wire() {
        let Store(_, blobs) = &store("present");
        let kept = image(&blobs.put(b"x").unwrap());
        let msgs = vec![Message { images: vec![kept.clone()], ..Message::tool("c", "r") }];
        assert!(matches!(blobs.present(&msgs), Cow::Borrowed(_)));
        let mut both = msgs.clone();
        both[0].images.push(image(&"f".repeat(64)));
        assert_eq!(blobs.present(&both)[0].images, vec![kept]);
    }
}
