//! Where the model goes instead of construct's own home, which the shell
//! never reaches: the tools this build has for what lives there, and the
//! settings file the edit tool changes through its broker (#555).

use super::PolicyTools;
use std::path::Path;

/// Where the model goes instead, naming only the tools this build has:
/// " Load a skill with …, change it with … (…); past sessions are in …."
pub(super) fn home_tools(tools: &PolicyTools, skills: &Path) -> String {
    let files = format!("(its files can be read under {})", skills.display());
    let mut said: Vec<String> = match (tools.skill_view, tools.skill_manage) {
        (Some(v), Some(m)) => vec![format!("load a skill with {v}, change it with {m} {files}")],
        (Some(v), None) => vec![format!("load a skill with {v} {files}")],
        (None, Some(m)) => vec![format!("change a skill with {m} {files}")],
        (None, None) => vec![],
    };
    said.extend(tools.journal_query.map(|q| format!("past sessions are in {q}")));
    let text = said.join("; ");
    let mut chars = text.chars();
    match chars.next() {
        Some(c) => format!(" {}{}.", c.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

/// Where construct's settings are and how to change them, when this build
/// can edit them: " Its settings are in …; read that file and change it with …."
pub fn settings(tools: &PolicyTools, construct_home: &Path) -> String {
    let config = crate::home::Paths { home: construct_home.to_path_buf() }.config();
    match tools.edit {
        Some(edit) => format!(
            " Its settings are in {}: read that file and change it with the {edit} tool, never the shell (the {} directory itself and its other files are not readable directly).",
            config.display(),
            construct_home.display()
        ),
        None => String::new(),
    }
}
