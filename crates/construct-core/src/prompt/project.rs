//! The project's own instructions file in the prompt, cut at a fixed size. The
//! cut is never silent: the model is told where to read on, and the prompt
//! view says how much it did not see.

use super::parts::{self, Kind, LeftOut, Prompt, Section};
use std::path::Path;

const MAX: usize = 8000;

/// The first of `AGENTS.md` and `CLAUDE.md` that can be read.
pub(super) fn add(p: &mut Prompt, cwd: &Path) {
    let found = ["AGENTS.md", "CLAUDE.md"]
        .into_iter()
        .find_map(|name| std::fs::read_to_string(cwd.join(name)).ok().map(|text| (name, text)));
    let Some((name, text)) = found else {
        p.left_out.push(LeftOut { name: parts::PROJECT, why: "no AGENTS.md or CLAUDE.md here".into() });
        return;
    };
    let trimmed = text.trim();
    let note = (trimmed.len() > MAX).then(|| {
        let shown = crate::text::head(trimmed, MAX);
        format!(
            "{name} is cut: the model sees {} of {} lines ({} of {} bytes)",
            shown.lines().count(),
            trimmed.lines().count(),
            shown.len(),
            trimmed.len()
        )
    });
    let text = instructions(name, &text);
    p.sections.push(Section { kind: Kind::Project, name: parts::PROJECT, text, note });
}

/// Format `AGENTS.md`/`CLAUDE.md` for the system prompt, explicitly telling
/// the model when the file was truncated and what `read` offset continues it (#452).
pub(super) fn instructions(name: &str, text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.len() <= MAX {
        return format!("\n# Project instructions ({name})\n{trimmed}\n");
    }
    let prefix = crate::text::head(trimmed, MAX);
    let shown_lines = prefix.lines().count();
    let total_lines = trimmed.lines().count();
    format!(
        "\n# Project instructions ({name})\n{prefix}\n\n[… {name} truncated: showing {shown_lines} of {total_lines} lines ({} of {} bytes); use read on {name} with offset={} for the rest (e.g. test/check commands and conventions)]\n",
        prefix.len(),
        trimmed.len(),
        shown_lines + 1
    )
}
