//! The skills one session can reach: the current repo's kit (when construct
//! runs in a repo) stacked over the global library.
//!
//! The design choice: the kit comes first everywhere a name is looked up, so
//! a kit skill hides a global one of the same name. Every reader (the tools,
//! the prompt's skill index, the learning pass, the TUI's slash palette) asks a
//! `Stack` instead of rebuilding the order from a `Project`.

use super::{Library, Skill, Writer};
use crate::home::Paths;
use crate::project::Project;

/// A repo's own skills: its project kit's `skills/`, and the project they
/// belong to.
pub struct Kit {
    lib: Library,
    project: Project,
}

impl Kit {
    pub fn new(project: &Project) -> Self {
        Self { lib: Library::kit(project.skills_dir()), project: project.clone() }
    }

    /// The repo's name, as the prompt heads its kit with.
    pub fn name(&self) -> &str {
        &self.project.name
    }

    pub fn list(&self) -> Vec<Skill> {
        self.lib.list()
    }

    pub fn get(&self, name: &str) -> Option<Skill> {
        self.lib.get(name)
    }

    /// The kit, for writing: records which repo the kit belongs to first, so
    /// a kit is never written without its `project.json`.
    pub fn writable(&self) -> Writer<'_> {
        self.project.touch();
        Writer::new(&self.lib)
    }
}

/// The kit (when there is one) over the global library.
pub struct Stack {
    kit: Option<Kit>,
    global: Library,
}

impl Stack {
    pub fn new(paths: &Paths, project: Option<&Project>) -> Self {
        Self { kit: project.map(Kit::new), global: Library::new(paths) }
    }

    pub fn kit(&self) -> Option<&Kit> {
        self.kit.as_ref()
    }

    /// The libraries in lookup order: kit first.
    pub fn libs(&self) -> Vec<&Library> {
        self.kit.iter().map(|k| &k.lib).chain(std::iter::once(&self.global)).collect()
    }

    fn find(&self, name: &str) -> Option<&Library> {
        self.libs().into_iter().find(|l| l.get(name).is_some())
    }

    /// The library a `skill_manage` mutation targets: an existing kit skill
    /// stays in the kit; a new `"project"` skill goes to the kit (touching it
    /// first); everything else goes to the global library. The built-in skill
    /// is read-only.
    pub fn writable(&self, name: Option<&str>, scope: Option<&str>) -> Result<Writer<'_>, String> {
        if name == Some(super::BUILTIN) || name == Some(super::CREATOR) {
            return Err(format!("{} is built in and cannot be changed", name.unwrap_or_default()));
        }
        let kit = self.kit.as_ref();
        match (scope, name.and_then(|n| kit.filter(|k| k.get(n).is_some()))) {
            (_, Some(k)) => Ok(Writer::new(&k.lib)),
            (Some("project"), None) => match kit {
                Some(k) => Ok(k.writable()),
                None => Err("not in a git repo, so there is no project kit; use scope 'global' (the default)".into()),
            },
            _ => Ok(Writer::new(&self.global)),
        }
    }

    /// A skill as the model reads it: where it lives, then its SKILL.md and
    /// linked files (or the one `file`). The `skill` tool and a user's
    /// `/<skill>` both load through here, so the model sees the same text.
    pub fn load(&self, name: &str, file: Option<&str>) -> Result<String, String> {
        if name == super::BUILTIN {
            let body = super::builtin::view(file)?;
            let head = if file.is_none() { "[built-in]\n".to_string() } else { String::new() };
            return Ok(format!("{head}{body}"));
        }
        let lib = self.find(name).unwrap_or(&self.global);
        let body = lib.view(name, file)?;
        let head = if file.is_none() { format!("[{}]\n", lib.locate(name)) } else { String::new() };
        Ok(format!("{head}{body}"))
    }

    /// Whether the kit or global library has a skill (the built-in one alone
    /// does not turn the skills tool group on from the first request).
    pub fn has_library_skills(&self) -> bool {
        self.libs().into_iter().any(|lib| !lib.list().is_empty())
    }

    /// Every library skill (kit over global, a kit skill hiding a global one
    /// of the same name), sorted by name, without the built-in skill. This is
    /// what the TUI lists as slash commands.
    pub fn library(&self) -> Vec<Skill> {
        let mut out: Vec<Skill> = Vec::new();
        for lib in self.libs() {
            for s in lib.list() {
                if !out.iter().any(|o| o.name == s.name) {
                    out.push(s);
                }
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    /// Every reachable skill, sorted by name: the built-in skill plus the
    /// library, with the built-in winning a name collision.
    pub fn all(&self) -> Vec<Skill> {
        let mut out: Vec<Skill> = vec![super::builtin::skill()];
        out.extend(self.library().into_iter().filter(|s| s.name != super::BUILTIN));
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    /// Where a reachable skill lives, for `skill_manage list` and results.
    pub fn locate(&self, name: &str) -> String {
        if name == super::BUILTIN {
            return "built-in".into();
        }
        self.find(name).map(|l| l.locate(name)).unwrap_or_else(|| self.global.locate(name))
    }
}
