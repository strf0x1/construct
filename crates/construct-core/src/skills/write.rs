//! Every change to a skill's files or record: the write side of a `Library`.
//!
//! The design choice: a `Writer` is handed out only where a write is meant to
//! land (`Stack::writable`, `Kit::writable`), and each write passes `guard`
//! before it touches disk, since a loaded skill enters the prompt. Reading
//! stays on `Library`.

use super::format::normalize;
use super::{Library, safe_join, valid_name};
use crate::clock::now;
use crate::home::write_atomic;

/// Line and byte delta of a skill write, for growth caps and `learn.log`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PatchDiff {
    pub added_lines: usize,
    pub removed_lines: usize,
    pub old_bytes: usize,
    pub new_bytes: usize,
}

impl PatchDiff {
    pub fn compute(old: &str, new: &str) -> Self {
        let diff = similar::TextDiff::from_lines(old, new);
        let mut added_lines = 0;
        let mut removed_lines = 0;
        for change in diff.iter_all_changes() {
            match change.tag() {
                similar::ChangeTag::Insert => added_lines += 1,
                similar::ChangeTag::Delete => removed_lines += 1,
                similar::ChangeTag::Equal => {}
            }
        }
        Self { added_lines, removed_lines, old_bytes: old.len(), new_bytes: new.len() }
    }

    pub fn net_bytes(&self) -> isize {
        self.new_bytes as isize - self.old_bytes as isize
    }

    pub fn summary(&self) -> String {
        format!("+{}/-{} lines, {:+} bytes", self.added_lines, self.removed_lines, self.net_bytes())
    }
}

/// Deterministic bound on how much a single learner patch may grow a skill (#6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PatchCap {
    pub max_added_lines: usize,
    pub max_net_bytes: usize,
}

impl PatchCap {
    pub fn check(&self, name: &str, diff: &PatchDiff) -> Result<(), String> {
        let net_growth = diff.new_bytes.saturating_sub(diff.old_bytes);
        if diff.added_lines > self.max_added_lines || net_growth > self.max_net_bytes {
            return Err(format!(
                "refused patch to {name}: {} exceeds per-patch growth cap (max +{} lines, +{} bytes)",
                diff.summary(),
                self.max_added_lines,
                self.max_net_bytes
            ));
        }
        Ok(())
    }
}

/// Default growth ceiling for learner-originated edits/patches to an existing skill.
/// Enough for a real pitfall or step fix; refuses task-narrative dumps.
pub const LEARNER_PATCH_CAP: PatchCap = PatchCap { max_added_lines: 25, max_net_bytes: 1200 };

/// One library, for writing.
pub struct Writer<'a> {
    lib: &'a Library,
}

impl<'a> Writer<'a> {
    pub(super) fn new(lib: &'a Library) -> Self {
        Self { lib }
    }

    /// The built-in skill is compiled into the binary; neither `skill_manage`
    /// nor the learning pass may write it.
    fn fixed(name: &str) -> Result<(), String> {
        if name == super::BUILTIN || name == super::CREATOR {
            return Err(format!(
                "{} is built in and cannot be changed",
                if name == super::CREATOR { super::CREATOR } else { super::BUILTIN }
            ));
        }
        Ok(())
    }

    /// Where a skill lives, for results the model reads back.
    pub fn locate(&self, name: &str) -> String {
        self.lib.locate(name)
    }

    /// A new skill, `author` recorded for the curator (`AGENT` for skills the
    /// agent wrote).
    pub fn create(&self, name: &str, content: &str, author: &str) -> Result<String, String> {
        Self::fixed(name)?;
        if !valid_name(name) {
            return Err("skill names are lowercase letters, digits and dashes, at most 64 chars".into());
        }
        if self.lib.dir.join(name).exists() {
            return Err(format!("{name} exists; use patch or edit"));
        }
        let content = normalize(name, content)?;
        write_atomic(&self.lib.dir.join(name).join("SKILL.md"), content.as_bytes()).map_err(|e| e.to_string())?;
        let author = author.to_string();
        self.lib.touch(name, |u| {
            u.created_at = now();
            u.last_used = now();
            u.author = author;
        });
        Ok(format!("created skill {name}"))
    }

    /// Rewrite a skill's SKILL.md whole.
    pub fn edit(&self, name: &str, content: &str) -> Result<String, String> {
        Self::fixed(name)?;
        let skill = self.lib.get(name).ok_or_else(|| self.lib.not_found(name))?;
        let content = normalize(name, content)?;
        write_atomic(&skill.dir.join("SKILL.md"), content.as_bytes()).map_err(|e| e.to_string())?;
        self.lib.touch(name, |u| u.patches += 1);
        Ok(format!("rewrote {name}/SKILL.md"))
    }

    /// Rewrite one file of a skill. `new` is what the guard checks, before
    /// anything is read; `apply` turns the file's text into the updated text
    /// (the skill tool passes the editor's exact-match replace), so the library
    /// does not depend on `tools`.
    pub fn patch(
        &self,
        name: &str,
        file: Option<&str>,
        new: &str,
        apply: impl FnOnce(&str) -> Result<String, String>,
    ) -> Result<String, String> {
        Self::fixed(name)?;
        let skill = self.lib.get(name).ok_or_else(|| self.lib.not_found(name))?;
        let path = safe_join(&skill.dir, file.unwrap_or("SKILL.md"))?;
        if let Some(why) = crate::guard::check(new) {
            return Err(why);
        }
        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let updated = apply(&text)?;
        write_atomic(&path, updated.as_bytes()).map_err(|e| e.to_string())?;
        self.lib.touch(name, |u| u.patches += 1);
        Ok(format!("patched {name}/{}", file.unwrap_or("SKILL.md")))
    }

    /// Rewrite a skill's SKILL.md whole, refusing growth past `cap`.
    pub fn edit_capped(&self, name: &str, content: &str, cap: PatchCap) -> Result<(String, PatchDiff), String> {
        Self::fixed(name)?;
        let skill = self.lib.get(name).ok_or_else(|| self.lib.not_found(name))?;
        let path = skill.dir.join("SKILL.md");
        let old = std::fs::read_to_string(&path).unwrap_or_default();
        let content = normalize(name, content)?;
        let diff = PatchDiff::compute(&old, &content);
        cap.check(name, &diff)?;
        write_atomic(&path, content.as_bytes()).map_err(|e| e.to_string())?;
        self.lib.touch(name, |u| u.patches += 1);
        Ok((format!("rewrote {name}/SKILL.md ({})", diff.summary()), diff))
    }

    /// Rewrite one file of a skill, refusing growth past `cap`.
    pub fn patch_capped(
        &self,
        name: &str,
        file: Option<&str>,
        new: &str,
        cap: PatchCap,
        apply: impl FnOnce(&str) -> Result<String, String>,
    ) -> Result<(String, PatchDiff), String> {
        Self::fixed(name)?;
        let skill = self.lib.get(name).ok_or_else(|| self.lib.not_found(name))?;
        let rel = file.unwrap_or("SKILL.md");
        let path = safe_join(&skill.dir, rel)?;
        if let Some(why) = crate::guard::check(new) {
            return Err(why);
        }
        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let updated = apply(&text)?;
        let diff = PatchDiff::compute(&text, &updated);
        cap.check(name, &diff)?;
        write_atomic(&path, updated.as_bytes()).map_err(|e| e.to_string())?;
        self.lib.touch(name, |u| u.patches += 1);
        Ok((format!("patched {name}/{rel} ({})", diff.summary()), diff))
    }

    /// Add or replace a support file under references/, templates/ or scripts/.
    pub fn write_file(&self, name: &str, file: &str, content: &str) -> Result<String, String> {
        Self::fixed(name)?;
        let skill = self.lib.get(name).ok_or_else(|| self.lib.not_found(name))?;
        if !["references/", "templates/", "scripts/"].iter().any(|p| file.starts_with(p)) {
            return Err("support files go under references/, templates/ or scripts/".into());
        }
        let path = safe_join(&skill.dir, file)?;
        if let Some(why) = crate::guard::check(content) {
            return Err(why);
        }
        write_atomic(&path, content.as_bytes()).map_err(|e| e.to_string())?;
        self.lib.touch(name, |u| u.patches += 1);
        Ok(format!("wrote {name}/{file}"))
    }

    /// Remove one support file; a whole skill is archived instead.
    pub fn remove_file(&self, name: &str, file: &str) -> Result<String, String> {
        Self::fixed(name)?;
        let skill = self.lib.get(name).ok_or_else(|| self.lib.not_found(name))?;
        if file == "SKILL.md" {
            return Err("use delete to remove a whole skill".into());
        }
        std::fs::remove_file(safe_join(&skill.dir, file)?).map_err(|e| e.to_string())?;
        Ok(format!("removed {name}/{file}"))
    }

    /// Move a skill to .archive/. `absorbed_into` names the skill that took
    /// over its content, which must already exist.
    pub fn archive(&self, name: &str, absorbed_into: Option<&str>) -> Result<String, String> {
        Self::fixed(name)?;
        let skill = self.lib.get(name).ok_or_else(|| self.lib.not_found(name))?;
        if self.lib.usage().get(name).is_some_and(|u| u.pinned) {
            return Err(format!("{name} is pinned"));
        }
        if let Some(into) = absorbed_into.filter(|s| !s.is_empty())
            && self.lib.get(into).is_none()
        {
            return Err(format!("absorbed_into {into:?} doesn't exist; create or patch it first"));
        }
        let dest = self.lib.dir.join(".archive").join(format!("{name}-{}", now()));
        let dir = dest.parent().ok_or_else(|| format!("{name}: archive path has no parent"))?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        std::fs::rename(&skill.dir, &dest).map_err(|e| e.to_string())?;
        Ok(match absorbed_into {
            Some(i) if !i.is_empty() => format!("archived {name} (absorbed into {i})"),
            _ => format!("archived {name}"),
        })
    }

    /// Pin or unpin a skill: the curator never archives a pinned one.
    pub fn pin(&self, name: &str, pinned: bool) -> Result<(), String> {
        Self::fixed(name)?;
        self.lib.get(name).ok_or_else(|| self.lib.not_found(name))?;
        self.lib.touch(name, |u| u.pinned = pinned);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn writer(tag: &str) -> (std::path::PathBuf, Library) {
        let dir = std::env::temp_dir().join(format!("construct-write-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (dir.clone(), Library::new(&crate::config::Paths { home: dir }))
    }

    fn skill(name: &str, body: &str) -> String {
        format!("---\nname: {name}\ndescription: when to use it\n---\n\n{body}\n")
    }

    #[test]
    fn patch_diff_counts_lines_and_bytes() {
        let d = PatchDiff::compute("a\nb\n", "a\nc\nd\n");
        assert_eq!(d.added_lines, 2);
        assert_eq!(d.removed_lines, 1);
        assert_eq!(d.net_bytes(), 2);
        assert_eq!(d.summary(), "+2/-1 lines, +2 bytes");
    }

    #[test]
    fn edit_capped_allows_at_threshold_and_refuses_just_past() {
        let (dir, lib) = writer("edit-cap");
        let w = Writer::new(&lib);
        w.create("tally", &skill("tally", "1. One."), super::super::AGENT).unwrap();
        let cap = PatchCap { max_added_lines: 25, max_net_bytes: 1200 };
        // Exactly 25 added lines, within bytes: old body 1 line -> 26 lines.
        let mut body = String::from("1. One.");
        for i in 2..=26 {
            body.push_str(&format!("\n{i}. Step."));
        }
        let (msg, _) = w.edit_capped("tally", &skill("tally", &body), cap).unwrap();
        assert!(msg.contains("lines,") && msg.contains("bytes"), "{msg}");
        assert_eq!(lib.usage()["tally"].patches, 1);
        // +1 past threshold in a single patch from a fresh one-line skill.
        w.create("fresh", &skill("fresh", "1. One."), super::super::AGENT).unwrap();
        let before = std::fs::read_to_string(dir.join("skills/fresh/SKILL.md")).unwrap();
        let mut body2 = String::from("1. One.");
        for i in 2..=27 {
            body2.push_str(&format!("\n{i}. Step."));
        }
        let err = w.edit_capped("fresh", &skill("fresh", &body2), cap).unwrap_err();
        assert!(err.contains("refused patch") && err.contains("exceeds per-patch growth cap"), "{err}");
        assert_eq!(std::fs::read_to_string(dir.join("skills/fresh/SKILL.md")).unwrap(), before);
        assert_eq!(lib.usage()["fresh"].patches, 0);
        assert_eq!(lib.usage()["tally"].patches, 1);
        // Byte cap: net growth of 11 bytes past a 10-byte cap, no new lines.
        w.create("tiny", &skill("tiny", "1. One."), super::super::AGENT).unwrap();
        let small = PatchCap { max_added_lines: 25, max_net_bytes: 10 };
        let err = w.edit_capped("tiny", &skill("tiny", "1. One. xxxxxxxxxxx"), small).unwrap_err();
        assert!(err.contains("refused patch"), "{err}");
        // Shrinking succeeds with negative delta.
        let (msg, d) = w.edit_capped("tally", &skill("tally", "1. One."), cap).unwrap();
        assert!(d.net_bytes() < 0, "{msg}");
        assert!(msg.contains("bytes"), "{msg}");
        let _ = std::fs::remove_dir_all(dir);
        let _ = &body;
    }

    #[test]
    fn patch_capped_refuses_oversized_patch_without_writing() {
        let (dir, lib) = writer("patch-cap");
        let w = Writer::new(&lib);
        w.create("tally", &skill("tally", "1. One."), super::super::AGENT).unwrap();
        let cap = PatchCap { max_added_lines: 1, max_net_bytes: 1200 };
        let before = std::fs::read_to_string(dir.join("skills/tally/SKILL.md")).unwrap();
        let err =
            w.patch_capped("tally", None, "new", cap, |text| Ok(format!("{text}2. Two.\n3. Three.\n"))).unwrap_err();
        assert!(err.contains("refused patch"), "{err}");
        assert_eq!(std::fs::read_to_string(dir.join("skills/tally/SKILL.md")).unwrap(), before);
        let (msg, _) = w.patch_capped("tally", None, "new", cap, |text| Ok(format!("{text}2. Two.\n"))).unwrap();
        assert!(msg.contains("+1/-0 lines,"), "{msg}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
