//! An agent's edit to `config.toml`, brokered (#555, ADR 0098). The file
//! tools hand construct the file as the model wants it; construct loads it
//! with the startup loader, compares it with the file key by key, applies
//! inert changes, asks the user once with the diff for the ones that widen
//! access, refuses locked ones, and writes what was accepted atomically.
//!
//! The design choice: the model reads and edits a view of the file with
//! secrets hidden, and its edit is judged as settings, not text. So the
//! approval is triggered by the edit itself, the same as every other
//! approval in construct, and each changed key gets its own answer.

mod apply;
mod ask;
mod diff;
mod effect;
mod judge;
mod show;
mod target;
mod view;

pub use target::{Layer, Target, is_config, target};

use crate::config::{Config, Paths, write_atomic};
use crate::permission::{Access, Perms};
use judge::Judged;
pub use show::DANGER_PREFIX;
use show::{fragment_diff, short};
use std::path::{Path, PathBuf};
use tokio::sync::watch;
use toml_edit::DocumentMut;

pub use view::HIDDEN;

/// The key a brokered edit's tool result data carries its one-line notice
/// under, for the front end to show (`Report::notice`).
pub const NOTICE: &str = "config_notice";

/// What one brokered edit did.
#[derive(Debug, Clone)]
pub struct Report {
    /// One line per changed setting, for the model.
    pub text: String,
    /// Whether the file was written.
    pub written: bool,
    /// Whether anything took effect: written, or applied for this session.
    pub effective: bool,
    /// One line for the user about what applied without asking.
    pub notice: Option<String>,
}

/// What became of one change.
#[derive(Debug, Clone, PartialEq)]
enum Fate {
    Applied,
    Approved,
    Session,
    Denied,
    Unanswered,
    Refused(String),
}

impl Fate {
    fn written(&self) -> bool {
        matches!(self, Fate::Applied | Fate::Approved)
    }

    /// The journal's word.
    fn decision(&self) -> &'static str {
        match self {
            Fate::Applied => "applied",
            Fate::Approved | Fate::Session => "approved",
            Fate::Denied => "denied",
            Fate::Unanswered | Fate::Refused(_) => "refused",
        }
    }
}

/// One session's way to the file: who to ask, and how to hide secrets.
pub struct Broker<'a> {
    pub paths: &'a Paths,
    pub perms: &'a Perms,
    pub cancel: watch::Receiver<bool>,
    pub cwd: &'a Path,
    pub redact: &'a (dyn Fn(&str) -> String + Sync),
    /// Which file this edit writes: the global one or this project's (#583).
    pub layer: Layer,
}

impl Broker<'_> {
    /// The file on disk this broker edits.
    pub(super) fn target_path(&self) -> PathBuf {
        match self.layer {
            Layer::Global => self.paths.config(),
            Layer::Project => crate::config::project_config(self.paths, self.cwd),
        }
    }

    fn read_path(&self, path: &Path) -> Result<String, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => Ok(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(format!("couldn't read {}: {e}", path.display())),
        }
    }

    fn load_text(&self, text: &str) -> Result<Config, String> {
        match self.layer {
            Layer::Global => Config::load_text_global(self.paths, self.cwd, text),
            Layer::Project => Config::load_text_project(self.paths, self.cwd, text),
        }
        .map_err(|e| format!("config.toml would not load like that, so nothing was written: {e:#}"))
    }

    /// The file on disk, empty when there is none yet.
    pub fn disk(&self) -> Result<String, String> {
        self.read_path(&self.target_path())
    }

    /// `disk` as the model may see it.
    pub fn view(&self, disk: &str) -> String {
        view::view(disk, self.redact)
    }

    /// Judge, ask about and write `proposed`, the model's edit of the view of
    /// `base`. `base` must still be the file on disk, before and after asking.
    pub async fn propose(&self, base: &str, proposed: &str) -> Result<Report, String> {
        self.unchanged(base)?;
        let seen: toml::Table = toml::from_str(&self.view(base)).unwrap_or_default();
        let shown: toml::Table =
            toml::from_str(proposed).map_err(|e| format!("That isn't valid TOML, so nothing was written: {e}"))?;
        let disk: toml::Table = toml::from_str(base).unwrap_or_default();
        let mut doc: DocumentMut = proposed.parse().map_err(|e| format!("That isn't valid TOML: {e}"))?;
        view::restore(&mut doc, &seen, &disk)?;
        let text = doc.to_string();
        let merged = self.load_text(&text)?;
        let new: toml::Table = toml::from_str(&text).map_err(|e| e.to_string())?;
        let changes = diff::changes(&disk, &new);
        if changes.is_empty() {
            if text == base {
                return Err("That changes nothing in config.toml.".into());
            }
            write_atomic(&self.target_path(), text.as_bytes()).map_err(|e| format!("{e:#}"))?;
            let text = "config.toml: comments and layout only, no setting changed; written.".into();
            return Ok(Report { text, written: true, effective: true, notice: None });
        }
        let global_disk = self.read_path(&self.paths.config())?;
        let project_path = crate::config::project_config(self.paths, self.cwd);
        let project_disk = self.read_path(&project_path)?;
        let (old_g, old_p, new_g, new_p) = match self.layer {
            Layer::Global => (base.to_string(), project_disk.clone(), text.clone(), project_disk),
            Layer::Project => (global_disk.clone(), base.to_string(), global_disk, text.clone()),
        };
        let old_cfg = Config::file_config(&old_g, &old_p).ok();
        let new_cfg = Config::file_config(&new_g, &new_p)
            .map_err(|e| format!("config.toml would not load like that, so nothing was written: {e:#}"))?;
        let judged = judge::judge(changes, old_cfg.as_ref(), &new_cfg);
        let fates = self.decide(&judged, &seen, &shown, &merged).await;
        self.unchanged(base)?;
        let fates = self.write(base, &doc, &text, &judged, fates)?;
        self.remember(&judged, &fates, &merged);
        Ok(self.report(&judged, &fates, &seen, &shown))
    }

    /// Refuse when the file is not the one the edit was made to.
    fn unchanged(&self, base: &str) -> Result<(), String> {
        if self.disk()? != base {
            return Err("config.toml changed since you read it, so nothing was written; read it again.".into());
        }
        Ok(())
    }

    /// Write what was accepted: the whole edit when all of it was, else the
    /// accepted units laid into the file on disk. A part that doesn't load
    /// without the rest is not written at all.
    fn write(
        &self,
        base: &str,
        doc: &DocumentMut,
        text: &str,
        judged: &[Judged],
        mut fates: Vec<Fate>,
    ) -> Result<Vec<Fate>, String> {
        let accepted: Vec<&[String]> =
            judged.iter().zip(&fates).filter(|(_, f)| f.written()).map(|(j, _)| j.change.path.as_slice()).collect();
        let out = match accepted.len() {
            0 => return Ok(fates),
            n if n == judged.len() => text.to_string(),
            _ => apply::accepted(base, doc, &accepted)?,
        };
        if let Err(e) = self.load_text(&out) {
            let why = format!("it doesn't load without the changes that weren't accepted ({e:#})");
            for f in fates.iter_mut().filter(|f| f.written()) {
                *f = Fate::Refused(why.clone());
            }
            return Ok(fates);
        }
        write_atomic(&self.target_path(), out.as_bytes()).map_err(|e| format!("{e:#}"))?;
        Ok(fates)
    }

    /// Carry approvals into the session: an approved MCP server starts at the
    /// next reload without a second question, and approved sandbox places and
    /// permission allows are reachable now; a session answer does the same
    /// without writing the file.
    fn remember(&self, judged: &[Judged], fates: &[Fate], merged: &Config) {
        for (j, fate) in judged.iter().zip(fates) {
            if !matches!(fate, Fate::Approved | Fate::Session) {
                continue;
            }
            let keys: Vec<&str> = j.change.path.iter().map(String::as_str).collect();
            match keys.as_slice() {
                ["mcp", name] => {
                    let Some(server) = merged.mcp.get(*name) else { continue };
                    if *fate == Fate::Session {
                        self.perms.remember_session_mcp(name, server.clone());
                    } else {
                        self.perms.forget_session_mcp(name);
                        self.perms.approve_mcp(name, server.clone());
                    }
                }
                ["sandbox", list @ ("allow_read" | "allow_write")] => {
                    let access = if *list == "allow_write" { Access::Write } else { Access::Read };
                    let added = j.change.added().into_iter().filter_map(|v| v.as_str());
                    let roots = added.map(|p| effect::resolve(self.cwd, p).0).collect();
                    self.perms.grant_config_roots(access, roots);
                }
                ["permissions", "allow"] => {
                    let rules: Vec<String> =
                        j.change.added().into_iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
                    self.perms.allow_config_rules(&rules);
                }
                _ => {}
            }
        }
    }

    /// Journal every change and tell the model and the user what happened.
    fn report(&self, judged: &[Judged], fates: &[Fate], seen: &toml::Table, shown: &toml::Table) -> Report {
        let mut lines = vec![];
        let mut notice = vec![];
        for (j, fate) in judged.iter().zip(fates) {
            let key = j.change.key();
            // MCP entries reload at the next turn; approved sandbox places and
            // permission allows are live now.
            let live = matches!(fate, Fate::Approved | Fate::Session) && effect::can_apply_live(&j.change);
            let later = if live { "" } else { " (next session)" };
            let outcome = match fate {
                Fate::Applied => format!("applied{later}"),
                Fate::Approved => format!("approved{later}"),
                Fate::Session => "approved for this session (not written)".into(),
                Fate::Denied => "denied by user".into(),
                Fate::Unanswered => "refused: it widens access and nobody is here to approve it".into(),
                Fate::Refused(why) => format!("refused: {why}"),
            };
            if *fate == Fate::Applied {
                notice.push(format!("{key} → {}{later}", short(view::lookup_keys(shown, &j.change.path))));
            }
            let reason = match fate {
                Fate::Refused(why) => Some(why.clone()),
                Fate::Unanswered => Some("nobody to ask".into()),
                Fate::Session => Some("session only; config.toml not written".into()),
                _ => None,
            };
            self.perms.config_change(&key, &fragment_diff(&j.change.path, seen, shown), fate.decision(), reason);
            lines.push(format!("- {key}: {outcome}"));
        }
        let written = fates.iter().any(Fate::written);
        let effective = written || fates.iter().any(|f| matches!(f, Fate::Session));
        let head = if written { "config.toml updated:" } else { "config.toml unchanged:" };
        let notice = (!notice.is_empty()).then(|| format!("config: {}", notice.join(" · ")));
        Report { text: format!("{head}\n{}", lines.join("\n")), written, effective, notice }
    }
}
