//! What this home has learned, for the splash's tagline: the skills the
//! agent wrote and the entries memory keeps, counted on a thread once the
//! first frame is up. The splash says "learns as it goes" until there is
//! something learned to show, then shows it (ADR 0092). Counts and a skill's
//! name only: a memory entry's text never reaches the splash, which a
//! shared screen would show.

use crate::theme;
use construct_core::config::{MemoryConfig, Paths};
use construct_core::memory::Store;
use construct_core::skills::AGENT;
use ratatui::style::{Color, Style};
use ratatui::text::Span;
use std::path::Path;
use std::sync::mpsc;
use unicode_width::UnicodeWidthStr;

/// A skill the agent wrote this recently is named on the splash.
const NEW: u64 = 7 * 24 * 3600;

#[derive(Debug, Default, Clone, PartialEq)]
pub(super) struct Learned {
    /// Skills the agent wrote, in the libraries this directory reaches.
    pub(super) skills: usize,
    /// Entries across the memory stores this directory reaches.
    pub(super) remembered: usize,
    /// The newest of those skills, when it is under a week old.
    pub(super) newest: Option<String>,
}

impl Learned {
    /// Count it for a session started in `cwd` at `now` (Unix seconds).
    pub(super) fn gather(paths: &Paths, memory: &MemoryConfig, cwd: &Path, now: u64) -> Self {
        let store = Store::new(paths, memory).with_project(paths, cwd);
        let remembered = store.sections().iter().map(|s| s.entries.len()).sum();
        let (mut skills, mut seen, mut newest) = (0, Vec::new(), None::<(u64, String)>);
        for lib in store.skills(paths).libs() {
            let usage = lib.usage();
            // A kit's skill hides a global one of the same name.
            for s in lib.list() {
                if seen.contains(&s.name) {
                    continue;
                }
                seen.push(s.name.clone());
                let Some(u) = usage.get(&s.name).filter(|u| u.author == AGENT) else { continue };
                skills += 1;
                let fresh = now.saturating_sub(u.created_at) <= NEW;
                if fresh && newest.as_ref().is_none_or(|(at, _)| u.created_at > *at) {
                    newest = Some((u.created_at, s.name));
                }
            }
        }
        Self { skills, remembered, newest: newest.map(|(_, n)| n) }
    }

    /// Count it on a thread, so nothing on the UI path waits on the disk.
    pub(super) fn start(paths: Paths, memory: MemoryConfig) -> mpsc::Receiver<Self> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let cwd = std::env::current_dir().unwrap_or_default();
            let _ = tx.send(Self::gather(&paths, &memory, &cwd, construct_core::clock::now()));
        });
        rx
    }

    /// The tagline's words after its `◆ `, in the fullest form that fits
    /// `room` columns with the mark; `None` while nothing is learned (or
    /// nothing fits), and the splash keeps its claim.
    pub(super) fn line(&self, room: usize) -> Option<Vec<Span<'static>>> {
        let count =
            |n: usize, one: &str, many: &str| (n > 0).then(|| vec![num(n), word(if n == 1 { one } else { many })]);
        let skills = count(self.skills, " skill learned", " skills learned");
        let remembered = count(self.remembered, " thing remembered", " things remembered");
        let new =
            self.newest.as_ref().map(|n| vec![word("new: "), Span::styled(n.clone(), Style::new().fg(theme::ACCENT))]);
        let short = [count(self.skills, " skill", " skills"), count(self.remembered, " memory", " memories")];
        let forms = [vec![skills.clone(), remembered.clone(), new], vec![skills, remembered], short.to_vec()];
        forms
            .into_iter()
            .map(join)
            .find(|l| !l.is_empty() && 2 + l.iter().map(|s| s.content.width()).sum::<usize>() <= room)
    }
}

fn num(n: usize) -> Span<'static> {
    Span::styled(n.to_string(), Style::new().fg(Color::Rgb(205, 212, 240)))
}

fn word(w: &str) -> Span<'static> {
    Span::styled(w.to_string(), Style::new().fg(theme::SOFT))
}

/// The parts that are there, ` · ` between them.
fn join(parts: Vec<Option<Vec<Span<'static>>>>) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    for p in parts.into_iter().flatten() {
        if !out.is_empty() {
            out.push(word(" · "));
        }
        out.extend(p);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(l: Option<Vec<Span<'static>>>) -> Option<String> {
        l.map(|s| s.iter().map(|s| s.content.as_ref()).collect())
    }

    /// A fresh directory with a home in it; not a repo, so no project kit.
    fn home(name: &str) -> (std::path::PathBuf, Paths) {
        let dir = std::env::temp_dir().join(format!("construct-learned-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let paths = Paths { home: dir.join("home") };
        (dir, paths)
    }

    fn skill(paths: &Paths, name: &str, author: &str, created_at: u64) {
        let lib = paths.skills_dir();
        std::fs::create_dir_all(lib.join(name)).unwrap();
        std::fs::write(lib.join(name).join("SKILL.md"), format!("---\nname: {name}\ndescription: d\n---\nbody\n"))
            .unwrap();
        let path = lib.join(".usage.json");
        let mut usage: serde_json::Value =
            std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        usage[name] = serde_json::json!({ "author": author, "created_at": created_at });
        std::fs::write(path, usage.to_string()).unwrap();
    }

    #[test]
    fn counts_what_the_agent_wrote_and_memory_keeps_and_names_a_new_skill() {
        let (dir, paths) = home("counts");
        let now = 1_000 * NEW;
        skill(&paths, "release-notes", AGENT, now - 3600);
        skill(&paths, "old-habit", AGENT, now - 2 * NEW);
        skill(&paths, "copied-in", "", now);
        std::fs::create_dir_all(paths.memory_dir()).unwrap();
        std::fs::write(paths.memory_dir().join("MEMORY.md"), "uses fish\n§\nbuilds with mise").unwrap();
        std::fs::write(paths.memory_dir().join("USER.md"), "likes short answers").unwrap();
        let got = Learned::gather(&paths, &MemoryConfig::default(), &dir, now);
        assert_eq!(got, Learned { skills: 2, remembered: 3, newest: Some("release-notes".into()) });
    }

    #[test]
    fn a_fresh_home_has_nothing_to_show() {
        let (dir, paths) = home("fresh");
        let got = Learned::gather(&paths, &MemoryConfig::default(), &dir, 0);
        assert_eq!(got, Learned::default());
        assert_eq!(got.line(80), None, "the splash keeps its claim");
    }

    #[test]
    fn the_line_says_as_much_as_fits_and_counts_in_the_singular() {
        let l = Learned { skills: 7, remembered: 23, newest: Some("release-notes".into()) };
        assert_eq!(text(l.line(80)).as_deref(), Some("7 skills learned · 23 things remembered · new: release-notes"));
        assert_eq!(text(l.line(45)).as_deref(), Some("7 skills learned · 23 things remembered"));
        assert_eq!(text(l.line(30)).as_deref(), Some("7 skills · 23 memories"));
        assert_eq!(l.line(10), None);
        let one = Learned { skills: 1, remembered: 1, newest: None };
        assert_eq!(text(one.line(80)).as_deref(), Some("1 skill learned · 1 thing remembered"));
        let mem = Learned { skills: 0, remembered: 4, newest: None };
        assert_eq!(text(mem.line(80)).as_deref(), Some("4 things remembered"));
    }
}
