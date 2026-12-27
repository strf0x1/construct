//! Searching one file for grep: its matching lines, and whether it was
//! searched at all.
//!
//! The design choice: a file that turns out binary or can't be read is
//! reported as a `Skip`, never as a file with no matches.

use super::super::fs::display;
use super::super::unsearched::Skip;
use super::GREP_MAX;
use crate::sandbox::{Policy, open};
use crate::tools::Ctx;
use grep_regex::RegexMatcher;
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkFinish, SinkMatch};
use std::path::Path;

pub(super) fn searcher() -> Searcher {
    SearcherBuilder::new().binary_detection(BinaryDetection::quit(0)).line_number(true).build()
}

/// What one file held: how many lines matched, the first `GREP_MAX` of them,
/// and why it was not (all) searched, if it wasn't.
#[derive(Default)]
pub(super) struct Hits {
    pub(super) count: usize,
    pub(super) lines: Vec<Hit>,
    pub(super) skip: Option<Skip>,
}

/// One matching line: the text and the value a program gets.
#[derive(serde::Serialize)]
pub(super) struct Hit {
    path: String,
    line: u64,
    text: String,
    #[serde(skip)]
    orig_len: usize,
}

impl Hit {
    pub(super) fn line(&self) -> String {
        if self.orig_len > 300 {
            format!("{}:{}: {} [… line truncated at 300 of {} bytes]", self.path, self.line, self.text, self.orig_len)
        } else {
            format!("{}:{}: {}", self.path, self.line, self.text)
        }
    }
}

pub(super) fn search_file(
    ctx: &Ctx,
    searcher: &mut Searcher,
    matcher: &RegexMatcher,
    policy: &Policy,
    path: &Path,
) -> Hits {
    // Opened through the policy, so a file swapped for a link to outside is not read.
    let Ok(file) = open::open_read(policy, path) else {
        return Hits { skip: Some(Skip::Unreadable), ..Hits::default() };
    };
    collect(ctx, path, |sink| searcher.search_file(matcher, &file, sink))
}

/// `search_file` over text already in hand (construct's config, #555).
pub(super) fn search_text(ctx: &Ctx, matcher: &RegexMatcher, path: &Path, text: &str) -> Hits {
    collect(ctx, path, |sink| searcher().search_slice(matcher, text.as_bytes(), sink))
}

/// Gathers one file's hits. A line that isn't UTF-8 (Latin-1) is shown with
/// replacement characters rather than ending the file's search unseen.
struct Collect {
    shown: String,
    hits: Hits,
}

impl Sink for &mut Collect {
    type Error = std::io::Error;

    fn matched(&mut self, _: &Searcher, m: &SinkMatch<'_>) -> Result<bool, Self::Error> {
        self.hits.count += 1;
        if self.hits.lines.len() < GREP_MAX {
            let line = String::from_utf8_lossy(m.bytes());
            let raw = line.trim_end();
            let text = crate::text::truncate(raw, 300);
            let line = m.line_number().unwrap_or(0);
            self.hits.lines.push(Hit { path: self.shown.clone(), line, text, orig_len: raw.len() });
        }
        Ok(true)
    }

    fn finish(&mut self, _: &Searcher, end: &SinkFinish) -> Result<(), Self::Error> {
        if end.binary_byte_offset().is_some() {
            self.hits.skip = Some(Skip::Binary);
        }
        Ok(())
    }
}

/// The hits `search` reports to the sink it is given, as `path`'s.
fn collect(ctx: &Ctx, path: &Path, search: impl FnOnce(&mut Collect) -> std::io::Result<()>) -> Hits {
    let mut sink = Collect { shown: display(ctx.cwd(), path), hits: Hits::default() };
    if search(&mut sink).is_err() {
        sink.hits.skip = Some(Skip::Unreadable);
    }
    sink.hits
}
