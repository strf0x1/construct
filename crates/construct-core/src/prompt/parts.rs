//! The system prompt as labelled parts, so a person can see what it is made
//! of (`construct prompt`, `/prompt`).
//!
//! The one design choice a reader must know: the builder makes the sections
//! and the text sent is their concatenation, so the view cannot drift from
//! what the model gets. Only a recorded session, which kept nothing but its
//! text, is cut back into sections by heading (`Prompt::recorded`).

/// Where a section's words come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// construct's own fixed rules.
    Rules,
    /// Read from this machine, repository or config as the session starts.
    Live,
    /// The project's own instructions file.
    Project,
    /// What construct remembers and has learned.
    Learned,
    /// The one-line-per-skill index.
    Skills,
}

impl Kind {
    pub const ALL: [Self; 5] = [Self::Rules, Self::Live, Self::Project, Self::Learned, Self::Skills];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Rules => "built-in",
            Self::Live => "live values",
            Self::Project => "your file",
            Self::Learned => "learned",
            Self::Skills => "skills",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub kind: Kind,
    pub name: &'static str,
    /// Exactly what is sent, its leading blank line and heading included.
    pub text: String,
    /// Something a reader should know, such as a file that was cut.
    pub note: Option<String>,
}

/// A part this session's prompt does not have, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    pub name: &'static str,
    pub why: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prompt {
    pub sections: Vec<Section>,
    pub left_out: Vec<LeftOut>,
}

pub(super) const ENVIRONMENT: &str = "Environment";
pub(super) const SANDBOX: &str = "Sandbox";
pub(super) const PROJECT: &str = "Project instructions";
pub(super) const MEMORY: &str = "Memory";
pub(super) const LESSONS: &str = "Lessons";
pub(super) const KIT_SKILLS: &str = "Project skills";
pub(super) const SKILLS: &str = "Skills";
pub(super) const RULES: &str = "Rules";

/// The headings that open a section in recorded text, in prompt order.
const HEADINGS: [(&str, Kind, &str); 10] = [
    ("\n# Environment\n", Kind::Live, ENVIRONMENT),
    ("\n# Sandbox\n", Kind::Live, SANDBOX),
    ("\n# Project instructions (", Kind::Project, PROJECT),
    ("\n# What you know about the user [", Kind::Learned, MEMORY),
    ("\n# Your notes on this machine and its tools [", Kind::Learned, MEMORY),
    ("\n# Notes on this project", Kind::Learned, MEMORY),
    ("\n# Playbook", Kind::Learned, LESSONS),
    ("\n# Workflows that worked in this repo before", Kind::Learned, LESSONS),
    ("\n# Skills for this project (", Kind::Skills, KIT_SKILLS),
    ("\n# Skills — load with the ", Kind::Skills, SKILLS),
];

impl Prompt {
    /// The text the model gets.
    #[must_use]
    pub fn text(&self) -> String {
        self.sections.iter().map(|s| s.text.as_str()).collect()
    }

    /// Add a section, or record why there is none when `text` is empty.
    pub(super) fn add(&mut self, kind: Kind, name: &'static str, text: String, why_empty: &str) {
        if text.is_empty() {
            self.left_out.push(LeftOut { name, why: why_empty.to_string() });
        } else {
            self.sections.push(Section { kind, name, text, note: None });
        }
    }

    /// A past session's prompt, cut into sections at the headings construct
    /// writes. A project file may quote one of those headings, so a heading
    /// after the file's start counts only at its last occurrence.
    #[must_use]
    pub fn recorded(text: &str) -> Self {
        let mut marks = vec![(0, Kind::Rules, RULES)];
        for (heading, kind, name) in HEADINGS {
            let from = marks.last().map_or(0, |m| m.0);
            let Some(rest) = text.get(from..) else { continue };
            let after_file = marks.iter().any(|m| m.1 == Kind::Project);
            let Some(at) = (if after_file { rest.rfind(heading) } else { rest.find(heading) }) else { continue };
            // Several headings make one section (memory's three stores).
            if marks.last().is_none_or(|m| m.2 != name) {
                marks.push((from + at, kind, name));
            }
        }
        let ends: Vec<usize> = marks.iter().skip(1).map(|m| m.0).chain([text.len()]).collect();
        let sections = marks
            .iter()
            .zip(ends)
            .filter_map(|(&(start, kind, name), end)| {
                let text = text.get(start..end).filter(|t| !t.is_empty())?.to_string();
                Some(Section { kind, name, text, note: None })
            })
            .collect();
        Self { sections, left_out: vec![] }
    }
}

/// The lines that changed from `old` to `new`, as a unified diff; empty when
/// nothing did.
#[must_use]
pub fn diff(old: &str, new: &str) -> String {
    similar::TextDiff::from_lines(old, new).unified_diff().context_radius(1).to_string()
}
