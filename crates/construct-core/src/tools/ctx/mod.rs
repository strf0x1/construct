//! What a tool call runs with: the working directory, home paths, permissions,
//! memory and skill stores, and the cancellation flag. One per session,
//! shared by every tool through an `Arc`, so per-turn counters and the output
//! cap live here.
//!
//! The design choice: a tool asks `Ctx` for narrow operations rather than
//! reaching into its fields or process globals. Capabilities owned by optional
//! tool crates or the session (`http`, `jobs`, Deck's `boundary` and `github`
//! gateway) live on their own tools and on `Agent` instead of bloating `Ctx`.

mod access;
mod build;
mod config;
mod display;
mod knowledge;

pub(in crate::tools) use access::{Hint, SHELL_STOP_AFTER};

use super::{Call, Catalog, Output, ToolError, ToolSources};
use crate::config::{Config, Paths};
use crate::guard::{Redacted, Redactor};
use crate::permission::Perms;
use crate::skills::Stack;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::watch;

/// The most a tool result may hold, at any window (chars).
pub const OUTPUT_MAX: usize = 30_000;
/// One result's share of the budget. A quarter makes the cap `OUTPUT_MAX`
/// from about a 32k window up at four bytes a token (#95).
const RESULT_SHARE: f64 = 0.25;
/// A whole round's share: parallel calls split it, since the newest round is
/// never cut and ten reads at a single result's cap can fill a small window.
const ROUND_SHARE: f64 = 0.5;

pub struct Ctx {
    cwd: PathBuf,
    paths: Paths,
    cancel: watch::Receiver<bool>,
    memory: crate::memory::Store,
    /// The repo's kit skills over the global library.
    skills: Stack,
    /// The session's config, for the generated reference the skill tool serves.
    config: Config,
    /// The session's catalog, when this context belongs to a session that has
    /// one, for `reference/tools` and `reference/scripts`.
    catalog: Option<Arc<Catalog>>,
    /// The binary's registered tool sources and features, for generated
    /// references (`reference/tools`, `reference/scripts`).
    sources: ToolSources,
    /// Who may be asked, and what has been approved (`permission`).
    perms: Arc<Perms>,
    /// Session-scoped GitHub CLI broker policy (`github`, #496).
    github: Arc<crate::github::Session>,
    read_files: Mutex<HashSet<PathBuf>>,
    /// Each settings file as the model last read it, so a write is judged
    /// against it (#555, #583).
    config_seen: Mutex<HashMap<PathBuf, String>>,
    /// Shell calls the sandbox blocked this turn (`shell::STOP_AFTER`).
    shell_blocked: AtomicUsize,
    /// What one result may hold now: `OUTPUT_MAX`, or less on a small
    /// window (`size_results`).
    output_max: AtomicUsize,
    /// Session-scoped tool-output secret redactor (#450).
    redactor: Arc<Redactor>,
    /// Secrets scrubbed while writing spill files since the last drain.
    spill_redacted: AtomicUsize,
    /// Whether the front end draws images a result names (`display.rs`).
    shows_images: std::sync::atomic::AtomicBool,
    /// Whether the model is sent images a result attaches (`display.rs`).
    sees_images: std::sync::atomic::AtomicBool,
    /// Enforce `skills::LEARNER_PATCH_CAP` on `skill_manage` edits/patches (#6).
    learner_skill_cap: bool,
}

impl Ctx {
    /// Scrub secrets from `text` using this session's redactor (#450).
    pub fn redact(&self, text: &str) -> Redacted {
        self.redactor.redact(text)
    }

    /// Scrub secrets from a finished tool result (`text`, `value`, `message`),
    /// folding in any redactions performed while spilling, updating `data`,
    /// and emitting an observable `Event::Note` when anything was scrubbed.
    pub(in crate::tools) fn redact_call_result(
        &self,
        tool: &str,
        call: &Call,
        res: Result<Output, ToolError>,
    ) -> Result<Output, ToolError> {
        let mut total = self.spill_redacted.swap(0, Ordering::Relaxed);
        let out = match res {
            Ok(mut o) => {
                let r = self.redactor.redact(&o.text);
                if r.count > 0 {
                    o.text = r.text;
                    total += r.count;
                }
                if let Some(v) = o.value.as_mut() {
                    total += self.redactor.redact_json(v);
                }
                if total > 0 {
                    o.data = merge_redacted(o.data, total);
                }
                Ok(o)
            }
            Err(mut e) => {
                let r = self.redactor.redact(&e.message);
                if r.count > 0 {
                    e.message = r.text;
                    total += r.count;
                }
                if let Some(v) = e.value.as_deref_mut() {
                    total += self.redactor.redact_json(v);
                }
                if total > 0 {
                    e.data = Some(Box::new(merge_redacted(e.data.map(|d| *d), total).unwrap_or_default()));
                }
                Err(e)
            }
        };
        if total > 0 {
            call.emit(crate::event::Event::Note {
                class: "sandbox".into(),
                kind: "secret_redacted".into(),
                detail: format!("{tool}: redacted {total} secret{}", if total == 1 { "" } else { "s" }),
                count: total as u32,
            });
        }
        out
    }

    /// The session's working directory.
    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// The construct home directory (`$CONSTRUCT_HOME`).
    pub fn home(&self) -> &Path {
        &self.paths.home
    }

    /// The session's config, for generated references.
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// The session's catalog, when this context has one.
    pub fn catalog(&self) -> Option<&Arc<Catalog>> {
        self.catalog.as_ref()
    }

    /// The binary's Cargo features.
    pub fn features(&self) -> &'static [&'static str] {
        self.sources.features()
    }

    /// The binary's registered tool sources, for generated references.
    pub fn sources(&self) -> &ToolSources {
        &self.sources
    }

    /// Resolve a tool path argument against `cwd`, expanding a leading `~/`.
    pub fn resolve_path(&self, raw: &str) -> PathBuf {
        let p = raw.trim();
        let expanded = match p.strip_prefix("~/") {
            Some(rest) => {
                std::env::var_os("HOME").map(|h| PathBuf::from(h).join(rest)).unwrap_or_else(|| PathBuf::from(p))
            }
            None => PathBuf::from(p),
        };
        if expanded.is_absolute() { expanded } else { self.cwd.join(expanded) }
    }

    /// Whether the current turn has been interrupted.
    pub fn is_cancelled(&self) -> bool {
        *self.cancel.borrow()
    }

    /// A watch receiver for `tokio::select!` or blocking progress callbacks.
    pub fn cancel_signal(&self) -> watch::Receiver<bool> {
        self.cancel.clone()
    }

    /// Size the results of a round of `calls` calls to a prompt budget of
    /// `budget_tokens`, at the bytes per token the provider's counts showed
    /// (dense data can be under two), never under a page a model can use.
    pub(crate) fn size_results(&self, budget_tokens: u64, calls: usize, bytes_per_token: f64) {
        let bytes = budget_tokens as f64 * bytes_per_token;
        let one = (bytes * RESULT_SHARE).min(bytes * ROUND_SHARE / calls.max(1) as f64) as usize;
        self.output_max.store(one.clamp(1024, OUTPUT_MAX), Ordering::Relaxed);
    }

    /// The cap a result is held to (`cap_output`, `page_output`).
    fn output_max(&self) -> usize {
        self.output_max.load(Ordering::Relaxed)
    }

    /// Take rows from 1-based line `offset` up to this round's result cap,
    /// leaving `footer_reserve` bytes for a closing summary. The first row
    /// always goes in. Returns the page and its last line number.
    pub(in crate::tools) fn page_output(
        &self,
        offset: usize,
        footer_reserve: usize,
        rows: impl Iterator<Item = String>,
    ) -> (String, usize) {
        let max = self.output_max();
        let (mut out, mut end) = (String::new(), offset - 1);
        for row in rows {
            if !out.is_empty() && out.len() + row.len() + footer_reserve > max {
                break;
            }
            out.push_str(&row);
            end += 1;
        }
        (out, end)
    }

    /// Keep tool output inside the context budget. Long output keeps its head
    /// and tail; the whole thing is spilled to a file the model can read or grep.
    /// Secrets are redacted before writing any spill file or slicing (#450).
    pub fn cap_output(&self, kind: &str, text: &str) -> String {
        self.cap_output_cut(kind, text, 0)
    }

    /// `cap_output` for output whose middle `dropped` bytes the caller could
    /// not hold: the spill file isn't the whole thing, so it isn't called that.
    pub(in crate::tools) fn cap_output_cut(&self, kind: &str, text: &str, dropped: usize) -> String {
        let max = self.output_max();
        if text.len() <= max {
            return text.to_string();
        }
        let redacted = self.redactor.redact(text);
        if redacted.count > 0 {
            self.spill_redacted.fetch_add(redacted.count, Ordering::Relaxed);
        }
        let text = redacted.text.as_str();
        if text.len() <= max {
            return text.to_string();
        }
        let dir = self.paths.spill_dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(format!("{kind}-{}-{}.txt", std::process::id(), crate::clock::now_nanos()));
        let saved = std::fs::write(&path, text).is_ok();
        let head = crate::text::truncate(text, max / 2);
        let lines = text.lines().count();
        let path = path.display();
        let note = match (dropped, saved) {
            (0, true) => format!("{} bytes, {lines} lines total; full output in {path}", text.len()),
            (0, false) => format!("{} bytes, {lines} lines total", text.len()),
            (_, true) => format!(
                "the middle {dropped} bytes were dropped and can't be recovered; the rest of it, {} bytes, is in {path}. To keep everything, send the output to a file",
                text.len()
            ),
            (_, false) => format!("the middle {dropped} bytes were dropped and can't be recovered"),
        };
        format!("{head}\n\n[… {note} …]\n\n{}", crate::text::tail(text, max / 3))
    }

    /// A new user turn: per-turn counts start over.
    pub(crate) fn turn_began(&self) {
        self.shell_blocked.store(0, Ordering::Relaxed);
    }

    /// Shell calls blocked so far this turn.
    fn shell_blocks(&self) -> usize {
        self.shell_blocked.load(Ordering::Relaxed)
    }

    /// Count one more blocked shell call; the new total.
    fn shell_blocked(&self) -> usize {
        self.shell_blocked.fetch_add(1, Ordering::Relaxed) + 1
    }
}

fn merge_redacted(data: Option<Value>, count: usize) -> Option<Value> {
    match data {
        Some(Value::Object(mut map)) => {
            let prev = map.get("redacted").and_then(Value::as_u64).unwrap_or(0);
            map.insert("redacted".into(), json!(prev + count as u64));
            Some(Value::Object(map))
        }
        None => Some(json!({ "redacted": count })),
        other => other,
    }
}
